//! Reader actions and banners (Bulwark email-viewer.tsx and friends): view source, the
//! List-Unsubscribe banner (RFC 2369 / RFC 8058 one-click), read receipts (lib/mdn.ts, the
//! `readReceiptResponse` setting), forward as attachment, rules from a message
//! (quick-rules.ts), save an attachment to Files, download all attachments as a zip, calendar
//! invitations (CalendarEvent/parse), attached messages (Email/parse) and the notice for
//! bodies the server cut off (`isTruncated`).
//!
//! The reader's state for the open message lives in `ST`: `detach` drops it when a message starts
//! loading and `loaded` fills it once it is shown; `banners` turns it into the banners to draw.
//! The blocking parts (fetching, sending, saving) are functions a worker thread calls.
use crate::invite::{self, Method};
use crate::jmap::Client;
use crate::mail;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::sync::Arc;

/// Bulwark SOURCE_DISPLAY_LIMIT: more is cut in the view (the whole message is one Save away).
pub const SOURCE_DISPLAY_LIMIT: usize = 2 * 1024 * 1024;
const FILES_CAP: &str = "urn:ietf:params:jmap:filenode";
const SIEVE_CAP: &str = "urn:ietf:params:jmap:sieve";

// ---------------------------------------------------------------- headers

/// The first header `name` (case-insensitive) of a JMAP `headers` list, unfolded and trimmed.
pub fn header(headers: &[Value], name: &str) -> Option<String> {
    headers.iter().find(|h| h["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .and_then(|h| h["value"].as_str()).map(unfold)
}

/// Every header `name`, unfolded.
#[cfg(test)]
pub fn headers_all(headers: &[Value], name: &str) -> Vec<String> {
    headers.iter().filter(|h| h["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .filter_map(|h| h["value"].as_str()).map(unfold).collect()
}

pub fn unfold(v: &str) -> String {
    let mut out = String::new();
    let mut it = v.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\r' { continue; }
        if c == '\n' { while it.peek().is_some_and(|c| *c == ' ' || *c == '\t') { it.next(); } out.push(' '); continue; }
        out.push(c);
    }
    out.trim().to_string()
}

// ---------------------------------------------------------------- unsubscribe

/// The List-Unsubscribe choices of a message (Bulwark parseUnsubscribeUrls) and whether the
/// sender offers RFC 8058 one-click.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Unsub {
    pub http: Option<String>,
    pub mailto: Option<String>,
    pub one_click: bool,
}

impl Unsub {
    /// Bulwark prefers the web link, else the mail.
    pub fn prefers_http(&self) -> bool { self.http.is_some() }
}

/// A plain address check (Bulwark isValidEmail): one @, no spaces, a dotted domain.
pub fn valid_email(s: &str) -> bool {
    let s = s.trim();
    let Some((local, domain)) = s.split_once('@') else { return false };
    !local.is_empty() && !domain.is_empty() && !domain.contains('@') && domain.contains('.') && !domain.starts_with('.')
        && !domain.ends_with('.') && !domain.contains("..") && !s.chars().any(|c| c.is_whitespace() || c.is_control() || "<>(),;:\"[]\\".contains(c))
}

/// Only http, https and mailto with a valid address (Bulwark isValidUnsubscribeUrl).
pub fn valid_unsub_url(u: &str) -> bool {
    let u = u.trim();
    if let Some(rest) = u.strip_prefix("mailto:") { return valid_email(&pct_decode(rest.split('?').next().unwrap_or(""))); }
    let lower = u.to_ascii_lowercase();
    let host_ok = |r: &str| r.split(['/', '?', '#']).next().is_some_and(|h| !h.is_empty() && !h.contains(char::is_whitespace));
    lower.strip_prefix("https://").or(lower.strip_prefix("http://")).is_some_and(host_ok)
}

/// Bulwark parseUnsubscribeUrls plus RFC 8058: `post` is List-Unsubscribe-Post.
pub fn parse_unsubscribe(header: &str, post: Option<&str>) -> Option<Unsub> {
    let mut urls = vec![];
    let mut rest = header;
    while let Some(a) = rest.find('<') {
        let Some(b) = rest[a..].find('>') else { break };
        urls.push(rest[a + 1..a + b].trim().to_string());
        rest = &rest[a + b + 1..];
    }
    let http = urls.iter().find(|u| { let l = u.to_ascii_lowercase(); (l.starts_with("http://") || l.starts_with("https://")) && valid_unsub_url(u) }).cloned();
    let mailto = urls.iter().find(|u| u.starts_with("mailto:") && valid_unsub_url(u) && unsubscribe_mailto(u).is_some()).cloned();
    if http.is_none() && mailto.is_none() { return None; }
    let one_click = http.as_deref().is_some_and(|h| h.to_ascii_lowercase().starts_with("https://"))
        && post.is_some_and(|p| p.split(',').any(|x| x.trim().eq_ignore_ascii_case("List-Unsubscribe=One-Click")));
    Some(Unsub { http, mailto, one_click })
}

/// RFC 6068 percent-decoding (a "+" stays a plus); invalid UTF-8 is replaced.
pub fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) { out.push(h * 16 + l); i += 3; continue; }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// A List-Unsubscribe mailto: exactly one recipient from the address part, a one-line subject
/// (200 chars) and a short body (500 chars) (Bulwark parseUnsubscribeMailto).
pub fn unsubscribe_mailto(url: &str) -> Option<(String, Option<String>, Option<String>)> {
    let rest = url.strip_prefix("mailto:")?;
    let (addr, query) = match rest.split_once('?') { Some((a, q)) => (a, q), None => (rest, "") };
    let addrs: Vec<&str> = addr.split(',').filter(|a| !a.trim().is_empty()).collect();
    if addrs.len() != 1 { return None; }
    let to = pct_decode(addrs[0]).trim().to_string();
    if !valid_email(&to) { return None; }
    let (mut subject, mut body) = (None, None);
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else { continue };
        match k.to_ascii_lowercase().as_str() {
            "subject" => subject = Some(pct_decode(v)),
            "body" => body = Some(pct_decode(v)),
            _ => {}
        }
    }
    let subject = subject.map(|s| s.split(['\r', '\n']).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" ").trim().chars().take(200).collect::<String>()).filter(|s| !s.is_empty());
    let body = body.map(|b| b.chars().take(500).collect::<String>()).filter(|b| !b.is_empty());
    Some((to, subject, body))
}

/// RFC 8058 §4 wants a DKIM signature over the list headers before a one-click POST: the
/// results our server wrote (auth::assess, never a header the sender included) must report a
/// DKIM pass whose signing domain (header.d) aligns with the From domain, so a stranger's own
/// valid signature does not count. (Whether that signature covers List-Unsubscribe is not in
/// the results; an aligned signature from the sender is the closest the client can check.)
pub fn dkim_pass(trust: &crate::auth::Trust, from: &str) -> bool {
    let Some(d) = crate::auth::domain_of(from) else { return false };
    trust.trusted && crate::auth::aligned_dkim_pass(&trust.results, &d)
}

/// The trust in the Authentication-Results of message `m` read through `c`'s server.
pub fn trust_of(id: &str, m: &Value, c: &Client) -> crate::auth::Trust {
    let roles = mail::message_roles(id, m);
    let host = crate::avatars::host_of(&c.base);
    crate::auth::assess(m["headers"].as_array().map(|a| a.as_slice()).unwrap_or(&[]), &crate::auth::Origin::of(m, &host, &roles))
}

/// Authentication and spam checks to display for a message from its own account.
pub fn message_checks<'a>(id: &str, m: &'a Value, c: &Client) -> (crate::auth::Trust, &'a [Value]) {
    let roles = mail::message_roles(id, m);
    let host = crate::avatars::host_of(&c.base);
    crate::auth::detail_checks(m["headers"].as_array().map(Vec::as_slice).unwrap_or(&[]), &crate::auth::Origin::of(m, &host, &roles))
}

/// [`trust_of`] for the message on screen; no verdict when there is no signed-in client.
pub fn open_trust(m: &Value) -> crate::auth::Trust {
    ST.with(|s| {
        let s = s.borrow();
        s.client.as_ref().map(|c| trust_of(&s.id, m, c)).unwrap_or_default()
    })
}

/// Whether an address is on the public internet (not loopback, private, link-local, CGNAT,
/// unique-local, multicast or unspecified): a mail's link must not reach the user's own network.
pub fn public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_loopback() || v.is_private() || v.is_link_local() || v.is_unspecified() || v.is_broadcast() || v.is_multicast()
                || v.is_documentation() || o[0] == 0 || (o[0] == 100 && (64..128).contains(&o[1])) || o[0] >= 240)
        }
        IpAddr::V6(v) => {
            if let Some(m) = v.to_ipv4_mapped() { return public_ip(IpAddr::V4(m)); }
            let s = v.segments();
            !(v.is_loopback() || v.is_unspecified() || v.is_multicast() || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80)
        }
    }
}

/// The RFC 8058 POST: `List-Unsubscribe=One-Click` as a form body, no cookies or credentials.
/// Only https, only to a public address (resolved once and pinned, so DNS cannot swap it for
/// an internal one), and no redirects (RFC 8058 senders answer the POST themselves).
pub fn one_click_post(url: &str) -> Result<(), String> {
    if !url.to_ascii_lowercase().starts_with("https://") { return Err("One-click unsubscribe needs an https link.".into()); }
    let u = reqwest::Url::parse(url).map_err(|_| "The link is not a web address.".to_string())?;
    let host = u.host_str().ok_or("The link is not a web address.")?.trim_matches(['[', ']']).to_string();
    let port = u.port_or_known_default().unwrap_or(443);
    let addrs: Vec<std::net::SocketAddr> = std::net::ToSocketAddrs::to_socket_addrs(&(host.as_str(), port)).map_err(|e| e.to_string())?.collect();
    if addrs.is_empty() || addrs.iter().any(|a| !public_ip(a.ip())) { return Err("The unsubscribe link points into a private network.".into()); }
    post_form(url, Some((&host, addrs[0])))
}

fn post_form(url: &str, pin: Option<(&str, std::net::SocketAddr)>) -> Result<(), String> {
    let mut b = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(20))
        .user_agent("mdmail");
    if let Some((h, a)) = pin { b = b.resolve(h, a); }
    let http = b.build().map_err(|e| e.to_string())?;
    let r = http.post(url).header("Content-Type", "application/x-www-form-urlencoded").body("List-Unsubscribe=One-Click").send().map_err(|e| e.to_string())?;
    if r.status().is_redirection() { return Err("The sender's server redirected the request; open the link in a browser instead.".into()); }
    if r.status().is_success() { Ok(()) } else { Err(format!("The sender's server answered {}.", r.status())) }
}

// ---------------------------------------------------------------- names

/// The subject without Re:/Fwd:/AW:/WG: prefixes (Bulwark stripSubjectPrefixes).
pub fn strip_subject_prefixes(s: &str) -> String {
    let mut s = s.trim().to_string();
    loop {
        let lower = s.to_ascii_lowercase();
        let mut cut = None;
        for p in ["re", "fwd", "fw", "aw", "wg"] {
            if let Some(r) = lower.strip_prefix(p) {
                let r2 = r.trim_start();
                // optional [n]
                let r3 = if r2.starts_with('[') { r2.find(']').map(|i| r2[i + 1..].trim_start()).unwrap_or(r2) } else { r2 };
                if let Some(r4) = r3.strip_prefix(':') { cut = Some(s.len() - r4.len()); break; }
            }
        }
        match cut { Some(i) => s = s[i..].trim().to_string(), None => break }
    }
    s
}

/// "Fwd: <subject>" with its prefixes stripped; empty for a message without subject.
pub fn forward_subject(s: &str) -> String {
    let st = strip_subject_prefixes(s);
    if s.trim().is_empty() { String::new() } else if st.is_empty() { "Fwd:".into() } else { format!("Fwd: {st}") }
}

/// Bulwark sanitizePart: characters files can't have become "_", runs collapse, edges trimmed.
pub fn sanitize_part(s: &str, max: usize) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let c = if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c };
        if c == '_' && out.ends_with('_') { continue; }
        if c.is_whitespace() { if !out.ends_with(' ') { out.push(' '); } continue; }
        out.push(c);
    }
    let t = out.trim().trim_matches(|c| c == '.' || c == '_' || c == '-').to_string();
    t.chars().take(max).collect()
}

/// The name of a forwarded message: "{date}-{subject}.eml" (Bulwark emailExportFilename with
/// the fixed template, so no sender or recipient names leak to whoever receives it).
pub fn eml_export_name(m: &Value) -> String {
    let date = mail::parse_time(&m["receivedAt"]).or_else(|| mail::parse_time(&m["sentAt"]))
        .map(|t| t.format("%Y-%m-%d %H.%M.%S").to_string()).unwrap_or_else(|| "0000-00-00 00.00.00".into());
    let stem = sanitize_part(&format!("{date}-{}", m["subject"].as_str().unwrap_or("")), 200);
    format!("{}.eml", if stem.is_empty() { "email".into() } else { stem })
}

/// "attachments_<subject>.zip" (Bulwark attachmentsBundleFilename).
pub fn bundle_name(subject: &str) -> String {
    let stem = sanitize_part(subject.trim(), 200);
    if stem.is_empty() { "attachments.zip".into() } else { format!("attachments_{stem}.zip") }
}

/// Whether the shown body part was cut off by maxBodyValueBytes (Bulwark hasTruncatedDisplayedBody).
pub fn displayed_truncated(m: &Value) -> bool {
    ["htmlBody", "textBody"].iter().any(|k| m[*k][0]["partId"].as_str().is_some_and(|p| m["bodyValues"][p]["isTruncated"] == true))
}

/// The long-message notice: its detail line, and whether "Load full message" can still get more.
/// Opening a message fetches 2 MB of body and, when the shown part is cut, fetches again with
/// the 8 MB limit (Bulwark refetchTruncatedBodyValues); only a message whose refetch failed (or
/// that came from elsewhere) has the action, and a body still cut at 8 MB points at the source.
fn trunc_notice(m: &Value, step: &Step) -> (String, bool) {
    let limit = m["__bodyLimit"].as_u64().unwrap_or(crate::jmap::OPEN_BODY_MAX_BYTES);
    let can_load = limit < crate::jmap::TRUNCATED_BODY_REFETCH_MAX_BYTES;
    let mb = limit / 1_000_000;
    let detail = match step {
        Step::Failed(e) => format!("Could not load it: {e}"),
        _ if can_load => format!("The server sent the first {mb} MB of this long message."),
        _ => format!("Only the first {mb} MB is shown. Open View source and Save .eml for the whole message."),
    };
    (detail, can_load)
}

/// The source as shown: at most SOURCE_DISPLAY_LIMIT bytes, cut on a character boundary.
pub fn source_shown(text: &str) -> (&str, bool) {
    if text.len() <= SOURCE_DISPLAY_LIMIT { return (text, false); }
    let mut cut = SOURCE_DISPLAY_LIMIT;
    while !text.is_char_boundary(cut) { cut -= 1; }
    (&text[..cut], true)
}

// ---------------------------------------------------------------- state

/// Where a banner's action stands (its buttons and text follow it).
#[derive(Default, Clone, PartialEq, Debug)]
pub enum Step { #[default] Idle, Confirm, Busy, Done(String), Failed(String) }

/// A banner whose action has steps.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Banner { Unsubscribe, Receipt, FullBody, Invite }

struct Invite {
    loading: bool,
    error: Option<String>,
    ev: Value,
    method: Method,
    step: Step,
    status: String,
    organizer_me: bool,
    /// The owning login's own addresses (the answer goes out as that login).
    mine: Vec<String>,
    /// Bulwark's trust assessment: (warning, text) when the sender is not vouched for.
    trust: Option<(bool, String)>,
    /// The message's From address (a cancellation or proposal is judged by who sent it).
    sender: Option<String>,
    from_me: bool,
    /// A cancellation read against the calendar (G-002), until it is removed.
    cancel: Option<invite::CancelPlan>,
    /// A counter proposal read against the calendar (G-001), until it is applied.
    proposal: Option<invite::Proposal>,
    /// When "Remove from calendar" asked to confirm: a confirming press inside the double-click
    /// time of it is the same double click, not a confirmation.
    confirm_at: Option<std::time::Instant>,
}

#[derive(Default)]
enum View {
    #[default]
    Message,
    /// `raw` is the message exactly as downloaded (Save .eml writes it byte for byte);
    /// `full` its text for display and Copy.
    Source { raw: Arc<Vec<u8>>, full: String, cut: bool, stash: Option<crate::Current> },
    Eml { subject: String },
}

#[derive(Default)]
struct State {
    id: String,
    msg: Value,
    client: Option<Arc<Client>>,
    unsub: Option<Unsub>,
    unsub_step: Step,
    unsub_hidden: bool,
    mdn: bool,
    mdn_step: Step,
    trunc: bool,
    trunc_step: Step,
    invite: Option<Invite>,
    view: View,
    /// Save to Files: the Files account, its draft-18 shape and own folders (id, name, depth).
    files: Option<(String, bool, Vec<(String, String, i32)>)>,
    files_loading: bool,
    /// The sender-check details (SPF, DKIM, DMARC) are open.
    checks_open: bool,
}

thread_local! {
    static ST: RefCell<State> = RefCell::new(State::default());
}

/// Nothing may act on the message on screen from here on: its state (banners, source view, the
/// reply target) goes now, before its replacement has arrived, so a late result for it finds
/// nothing to act on.
pub fn detach() {
    ST.with(|s| *s.borrow_mut() = State::default());
}

fn is_open(id: &str) -> bool { ST.with(|s| s.borrow().id == id) }

/// The reader's state is that of `id` (it is the message on screen).
pub fn is_showing(id: &str) -> bool { is_open(id) }

/// What a shown message starts in the background (see [`loaded`]).
#[derive(Default)]
pub struct Followup {
    /// "Always send" read receipts: the message to send one for (its id the server's own).
    pub auto_receipt: Option<(Arc<Client>, Value)>,
    /// The calendar invitation to read ([`load_invite`]).
    pub invite: Option<InviteJob>,
    /// The Files folders are wanted for "Save to Files" ([`load_files`]).
    pub files: bool,
}

/// Assistant navigation exposes a receipt for manual review, without an automatic send.
pub(crate) const ASSISTANT_AUTO_RECEIPT: bool = false;

/// The open message is shown: work out its banners and what loads in the background.
pub fn loaded(c: Arc<Client>, m: &Value, id: &str, prefs: &crate::settings::Snapshot, may_send_receipt: bool) -> Followup {
    let headers = m["headers"].as_array().cloned().unwrap_or_default();
    // in the message's own account (a unified row's folder ids are not the active account's)
    let roles = mail::message_roles(id, m);
    let shared = mail::shared_account(id).is_some();
    let response = crate::settings::get_str(prefs, "readReceiptResponse", "ask");
    let other_login = mail::owner(id).is_some_and(|o| o != crate::unified::active_user());
    let offer = !shared && crate::mdn::should_offer(m, &roles, &response) && !crate::mdn::sent_this_run(&c, id);
    // "Always send" is the active login's setting; another login's message asks instead, and so
    // does a receipt asked for an address other than the Return-Path (RFC 8098 §2.1)
    let auto = may_send_receipt && offer && response == "always" && !other_login && crate::mdn::auto_send_ok(m);
    let unsub = header(&headers, "List-Unsubscribe").and_then(|h| parse_unsubscribe(&h, header(&headers, "List-Unsubscribe-Post").as_deref()));
    let invite_part = (crate::settings::get_bool(prefs, "calendarInvitationParsingEnabled", true) && c.has(invite::CAP)).then(|| invite::find_part(m)).flatten();
    ST.with(|s| {
        let mut s = s.borrow_mut();
        *s = State { id: id.to_string(), msg: m.clone(), client: Some(c.clone()), unsub, mdn: offer && !auto, trunc: displayed_truncated(m), ..Default::default() };
        if invite_part.is_some() {
            s.invite = Some(Invite { loading: true, error: None, ev: Value::Null, method: Method::Unknown, step: Step::Idle, status: String::new(), organizer_me: false, mine: vec![], trust: None, sender: None, from_me: false, cancel: None, proposal: None, confirm_at: None });
        }
    });
    let mut f = Followup::default();
    if auto {
        let mut m2 = m.clone();
        m2["id"] = json!(crate::unified::real_id(id));
        f.auto_receipt = Some((c.clone(), m2));
    }
    if let Some(part) = invite_part {
        // only the results our server wrote count; a header that is there but not ours reads as "present, unverified"
        let trust = trust_of(id, m, &c);
        f.invite = Some(InviteJob {
            client: c.clone(),
            id: id.to_string(),
            blob: part["blobId"].as_str().unwrap_or("").to_string(),
            other_login,
            // the message's own login answers: its addresses, not the active login's
            active: crate::my_addrs_cached(),
            from: m["from"][0]["email"].as_str().map(String::from),
            auth: trust.results.clone(),
            has_auth: trust.present,
        });
    }
    f.files = m["attachments"].as_array().is_some_and(|a| !a.is_empty()) && c.has(FILES_CAP)
        && ST.with(|s| { let mut s = s.borrow_mut(); let want = !s.files_loading && s.files.is_none(); if want { s.files_loading = true; } want });
    f
}

/// Automatic read-receipt followup when reopening a retained message that was previously only
/// previewed (or whose receipt has not yet been sent this run).
pub fn auto_receipt_followup(c: Arc<Client>, m: &Value, id: &str, prefs: &crate::settings::Snapshot) -> Option<Followup> {
    let roles = mail::message_roles(id, m);
    let shared = mail::shared_account(id).is_some();
    let response = crate::settings::get_str(prefs, "readReceiptResponse", "ask");
    let other_login = mail::owner(id).is_some_and(|o| o != crate::unified::active_user());
    let offer = !shared && crate::mdn::should_offer(m, &roles, &response) && !crate::mdn::sent_this_run(&c, id);
    let auto = offer && response == "always" && !other_login && crate::mdn::auto_send_ok(m);
    if !auto { return None; }
    ST.with(|s| {
        let mut s = s.borrow_mut();
        if s.id == id { s.mdn = false; }
    });
    let mut m2 = m.clone();
    m2["id"] = json!(crate::unified::real_id(id));
    Some(Followup { auto_receipt: Some((c, m2)), ..Default::default() })
}

/// The open message is shown with no server behind it (the demo data source, src/ui/demo.rs):
/// its banners from the message alone (list, read receipt, phishing), and an invitation given
/// already read (`invite`: the event, answerable). Nothing loads in the background; actions that
/// need a server are refused by the caller.
pub fn loaded_offline(m: &Value, id: &str, invite: Option<Value>) {
    let headers = m["headers"].as_array().cloned().unwrap_or_default();
    let unsub = header(&headers, "List-Unsubscribe").and_then(|h| parse_unsubscribe(&h, header(&headers, "List-Unsubscribe-Post").as_deref()));
    let mdn = crate::mdn::should_offer(m, &[], "ask");
    let from = m["from"][0]["email"].as_str().map(String::from);
    ST.with(|s| {
        *s.borrow_mut() = State { id: id.to_string(), msg: m.clone(), client: None, unsub, mdn, trunc: false, ..Default::default() };
        if let Some(ev) = invite {
            s.borrow_mut().invite = Some(Invite { loading: false, error: None, ev, method: Method::Request, step: Step::Idle, status: "needs-action".into(), organizer_me: false,
                mine: vec![], trust: None, sender: from, from_me: false, cancel: None, proposal: None, confirm_at: None });
        }
    });
}

/// A calendar invitation to read for the open message.
pub struct InviteJob {
    client: Arc<Client>,
    id: String,
    blob: String,
    other_login: bool,
    active: Vec<String>,
    from: Option<String>,
    auth: Vec<crate::auth::AuthResult>,
    has_auth: bool,
}

/// What reading an invitation found.
pub struct InviteRead {
    id: String,
    mine: Vec<String>,
    from: Option<String>,
    auth: Vec<crate::auth::AuthResult>,
    has_auth: bool,
    res: Result<(Value, Method, String, Option<invite::CancelPlan>, Option<invite::Proposal>), String>,
}

/// Read an invitation (blocking: a worker thread): the event, the answer already given, and
/// what a cancellation removes or a counter proposal changes in the calendar.
pub fn load_invite(j: InviteJob) -> InviteRead {
    let c2 = &j.client;
    let mut mine = if j.other_login {
        c2.identities().unwrap_or_default().iter().filter_map(|i| i["email"].as_str().map(String::from)).collect()
    } else { j.active };
    mine.push(c2.username.clone());
    let from = j.from;
    let res = invite::parse(c2, &j.blob).and_then(|(ev, m)| {
        // the stored copy carries the answer already given
        let stored = ev["uid"].as_str().and_then(|uid| invite::stored(c2, uid).ok().flatten());
        let status = stored.as_ref().and_then(|s| invite::my_participant(s, &mine)).or_else(|| invite::my_participant(&ev, &mine)).map(|p| p.1).unwrap_or_default();
        // what a cancellation removes or a counter proposal changes, read from the calendar
        let zone = iana_time_zone::get_timezone().unwrap_or_default();
        let (mut cancel, mut proposal) = (None, None);
        if matches!(m, Method::Cancel | Method::Counter) {
            if let Some(all) = ev["uid"].as_str().and_then(|uid| invite::stored_all(c2, uid).ok()) {
                if m == Method::Cancel { cancel = Some(invite::cancel_plan(&all, &ev, from.as_deref())); }
                else { proposal = invite::proposal(&all, &ev, from.as_deref(), &mine, &zone); }
            }
        }
        Ok((ev, m, status, cancel, proposal))
    });
    InviteRead { id: j.id, mine, from, auth: j.auth, has_auth: j.has_auth, res }
}

/// An invitation was read: its banner shows it (UI thread). False when the message is no longer open.
pub fn invite_loaded(r: InviteRead) -> bool {
    if !is_open(&r.id) { return false; }
    let InviteRead { mine, from, auth, has_auth, res, .. } = r;
    ST.with(|s| if let Some(inv) = s.borrow_mut().invite.as_mut() {
        inv.loading = false;
        match res {
            Ok((ev, m, status, cancel, proposal)) => {
                inv.organizer_me = invite::i_organize(&ev, &mine);
                // a message the user sent is not assessed (Bulwark: !userIsSender)
                let from_me = from.as_deref().is_some_and(|f| mine.iter().any(|x| x.eq_ignore_ascii_case(f)));
                inv.trust = if from_me { None } else { invite::trust(&ev, &m, from.as_deref(), &auth, has_auth, &mine) };
                inv.sender = from.clone(); inv.from_me = from_me; inv.cancel = cancel; inv.proposal = proposal;
                inv.ev = ev; inv.method = m; inv.status = status; inv.mine = mine;
            }
            Err(e) => inv.error = Some(e),
        }
    });
    true
}

// ---------------------------------------------------------------- banners

/// A button of a banner (`style`: 0 plain, 1 primary, 2 quiet).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RxAction {
    pub id: String,
    pub label: String,
    pub style: i32,
    pub enabled: bool,
}

/// A banner above the open message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RxBannerData {
    pub id: String,
    pub tone: String,
    pub icon: String,
    pub kicker: String,
    pub title: String,
    pub detail: String,
    pub extra: String,
    pub actions: Vec<RxAction>,
}

fn act(id: &str, label: &str, style: i32) -> RxAction { RxAction { id: id.into(), label: label.into(), style, enabled: true } }
fn act_off(id: &str, label: &str, style: i32) -> RxAction { RxAction { enabled: false, ..act(id, label, style) } }

#[allow(clippy::too_many_arguments)]
fn banner(id: &str, tone: &str, icon: &str, kicker: &str, title: &str, detail: &str, extra: &str, actions: Vec<RxAction>) -> RxBannerData {
    RxBannerData { id: id.into(), tone: tone.into(), icon: icon.into(), kicker: kicker.into(), title: title.into(), detail: detail.into(), extra: extra.into(), actions }
}

/// The sender-check warning (Bulwark 1.22.2 email-viewer `sender-check-warning`): our server's
/// SPF/DKIM/DMARC results do not back the From. "Details" opens the checks themselves.
fn sender_check_banner(s: &State) -> Option<RxBannerData> {
    let c = s.client.as_ref()?;
    let t = trust_of(&s.id, &s.msg, c);
    let from = s.msg["from"][0]["email"].as_str().unwrap_or("");
    let check = crate::auth::sender_check(&t, from)?;
    let tone = match check.status { crate::auth::CheckStatus::Failed => "rose", crate::auth::CheckStatus::Unverified => "amber" };
    let extra = if s.checks_open { crate::auth::check_lines(&t).join("\n") } else { String::new() };
    let toggle = if s.checks_open { act("hide", "Hide details", 2) } else { act("details", "Details", 2) };
    Some(banner("sender", tone, "\u{E7BA}", check.label(), &check.message(), crate::auth::CHECK_CAUTION, &extra, vec![toggle]))
}

/// "Details" / "Hide details" on the sender-check warning.
pub fn toggle_sender_checks(open: bool) { set_step(|s| s.checks_open = open); }

/// The banners of the open message.
pub fn current_banners() -> Vec<RxBannerData> { ST.with(|s| banners(&s.borrow())) }

fn banners(s: &State) -> Vec<RxBannerData> {
    let mut v = vec![];
    match &s.view {
        View::Source { cut, .. } => {
            let detail = if *cut { "Showing the first 2 MB. Save the .eml for the whole message." } else { "The message exactly as the server holds it." };
            v.push(banner("source", "neutral", "\u{E943}", "Message source", detail, "", "",
                vec![act("copy", "Copy source", 0), act("save", "Save .eml", 0), act("close", "Close", 1)]));
            return v;
        }
        View::Eml { subject } => {
            v.push(banner("eml", "neutral", "\u{E8A5}", "Attached message", if subject.is_empty() { "(no subject)" } else { subject }, "", "",
                vec![act("back", "Back to message", 1)]));
            return v;
        }
        View::Message => {}
    }
    // above the phishing mark, as in Bulwark (refresh_banners may still put others above it)
    if let Some(b) = sender_check_banner(s) { v.push(b); }
    if crate::ui::actions::links_off_at_open(&s.msg, false) {
        v.push(banner("phish", "rose", "\u{E7BA}", "", "Phishing warning",
            "This message is marked as phishing. Its links are turned off.", "", vec![]));
    }
    if s.trunc {
        let busy = s.trunc_step == Step::Busy;
        let (detail, can_load) = trunc_notice(&s.msg, &s.trunc_step);
        let actions = if !can_load { vec![] } else if busy { vec![act_off("full", "Loading\u{2026}", 1)] } else { vec![act("full", "Load full message", 1)] };
        v.push(banner("trunc", "amber", "\u{E7BA}", "Long message", "Only part of this message is shown.", &detail, "", actions));
    }
    if let Some(inv) = &s.invite { v.push(invite_banner(inv)); }
    if s.mdn {
        let by = crate::mdn::requested_by(s.msg["headers"].as_array().map(|a| a.as_slice()).unwrap_or(&[])).unwrap_or_default();
        match &s.mdn_step {
            Step::Done(t) => v.push(banner("mdn", "mint", "\u{E73E}", "Read receipt", t, "", "", vec![])),
            step => {
                let busy = *step == Step::Busy;
                let detail = match step { Step::Failed(e) => format!("Requested by {by}. Not sent: {e}"), _ => format!("Requested by {by}") };
                v.push(banner("mdn", "sky", "\u{E8C3}", "Read receipt", "The sender asked to be notified when you open this message.", &detail, "",
                    vec![if busy { act_off("send", "Sending…", 0) } else { act("send", "Send receipt", 0) }, act("ignore", "Ignore", 0)]));
            }
        }
    }
    // the idle state is a quiet "Unsubscribe" link in the message header ([`unsub_link`]), and a
    // finished unsubscribe is a toast: only the confirm step, its busy state and a failure are banners
    if let (Some(u), false) = (&s.unsub, s.unsub_hidden) {
        if !matches!(s.unsub_step, Step::Idle | Step::Done(_)) {
            let how = unsub_how_for(u, &s.id, &s.msg, s.client.as_deref());
            v.push(unsub_banner(&how, &s.unsub_step));
        }
    }
    v
}

/// The tooltip of the header's "Unsubscribe" link: how it unsubscribes. None: the open message
/// has no such link (not from a list, dismissed, or its unsubscribe is under way or done).
pub fn unsub_link() -> Option<String> {
    if ST.with(|s| { let s = s.borrow(); s.unsub.is_none() || s.unsub_hidden || s.unsub_step != Step::Idle }) { return None; }
    Some(match unsub_how() {
        Some(UnsubHow::Post(_)) => "Unsubscribe with one click".to_string(),
        Some(UnsubHow::Browser(_)) => "Opens the unsubscribe page in your browser".to_string(),
        Some(UnsubHow::Mail { to, .. }) => format!("Sends an unsubscribe email to {to}"),
        _ => "Unsubscribe from this list".to_string(),
    })
}

fn unsub_banner(how: &UnsubHow, step: &Step) -> RxBannerData {
    let text = match how {
        UnsubHow::Post(_) => "Unsubscribes with one click, without opening a page.",
        UnsubHow::Browser(_) => "The unsubscribe page opens in your browser.",
        UnsubHow::Mail { .. } => "An unsubscribe email will be sent from your account.",
        UnsubHow::Invalid(e) => e.as_str(),
    };
    match step {
        Step::Confirm | Step::Busy => {
            let busy = *step == Step::Busy;
            // the sender wrote this: show exactly what goes where before anything is sent
            let (detail, extra) = match how {
                UnsubHow::Mail { to, subject, body } => (
                    format!("To: {to}{}", subject.as_deref().map(|s| format!("  ·  Subject: {s}")).unwrap_or_default()),
                    body.clone().unwrap_or_default(),
                ),
                _ => (text.to_string(), String::new()),
            };
            banner("unsub", "amber", "\u{E8F8}", "Newsletter", "Unsubscribe from this sender?", &detail, &extra,
                vec![if busy { act_off("confirm", "Unsubscribing…", 1) } else { act("confirm", "Confirm", 1) }, act("cancel", "Cancel", 0)])
        }
        Step::Done(t) => banner("unsub", "mint", "\u{E73E}", "Newsletter", t, "", "", vec![act("dismiss", "Dismiss", 2)]),
        Step::Failed(e) => banner("unsub", "amber", "\u{E7BA}", "Newsletter", "Unable to unsubscribe", e, "", vec![act("dismiss", "Dismiss", 2)]),
        Step::Idle => banner("unsub", "neutral", "\u{E715}", "Newsletter", "This message came from a mailing list.", text, "",
            vec![act("start", "Unsubscribe", 0), act("dismiss", "Dismiss", 2)]),
    }
}

fn invite_banner(inv: &Invite) -> RxBannerData {
    if inv.loading { return banner("invite", "sky", "\u{E787}", "Calendar invitation", "Loading event details…", "", "", vec![]); }
    if let Some(e) = &inv.error { return banner("invite", "amber", "\u{E787}", "Calendar invitation", "Could not read invitation", e, "", vec![]); }
    let ev = &inv.ev;
    let title = ev["title"].as_str().filter(|t| !t.trim().is_empty()).unwrap_or("(untitled event)");
    let zone = iana_time_zone::get_timezone().unwrap_or_default();
    let when = invite::when(ev, &zone);
    let mut extra: Vec<String> = vec![];
    let loc = invite::location(ev);
    if !loc.is_empty() { extra.push(loc); }
    if let Some((name, email)) = invite::organizer(ev) {
        extra.push(if inv.organizer_me { "You organise this event".into() } else if name != email && !email.is_empty() { format!("Organised by {name} <{email}>") } else { format!("Organised by {name}") });
    }
    let answerable = matches!(inv.method, Method::Request | Method::Add) && !inv.organizer_me && !inv.status.is_empty();
    if answerable { extra.push(format!("Your response: {}", invite::status_label(&inv.status))); }
    let (kicker, tone) = match inv.method {
        Method::Cancel => ("Event cancelled", "amber"),
        Method::Reply => ("Event response", "mint"),
        Method::Publish => ("Published event", "sky"),
        Method::Counter => ("Counter proposal", "amber"),
        Method::Refresh => ("Refresh request", "sky"),
        Method::DeclineCounter => ("Counter proposal declined", "amber"),
        _ => ("Calendar invitation", "sky"),
    };
    let mut detail = when;
    match &inv.step {
        Step::Done(t) => detail = format!("{detail}  ·  {t}"),
        Step::Failed(e) => detail = format!("{detail}  ·  {}{e}", if matches!(inv.method, Method::Cancel | Method::Counter) { "Not done: " } else { "Not sent: " }),
        _ => {}
    }
    if inv.method == Method::Reply {
        if let Some((who, st)) = ev["participants"].as_object().and_then(|o| o.values().find(|p| p["roles"]["owner"] != true && p["participationStatus"].as_str().is_some_and(|s| s != "needs-action"))
            .map(|p| (p["name"].as_str().map(String::from).or_else(|| invite::participant_email(p)).unwrap_or_default(), p["participationStatus"].as_str().unwrap_or("").to_string()))) {
            extra.push(format!("{who} responded {}", invite::status_label(&st).to_lowercase()));
        }
    }
    // a cancellation or counter proposal says what it is and, for a proposal, what it changes
    // (Bulwark cancel_info, counter_info(_organizer), buildInvitationChangeItems)
    match inv.method {
        Method::Cancel => extra.push("The organiser has cancelled this event.".into()),
        Method::Counter => {
            extra.push((if inv.organizer_me { "This attendee proposed changes to your event." } else { "This message proposes changes to an event." }).to_string());
            if let Some(p) = &inv.proposal {
                for (what, before, after) in &p.changes { extra.push(format!("{what}: {before} → {after}")); }
                // only the time is applied (`invite::PROPOSAL_KEYS`): the rest is named
                if !p.ignored.is_empty() { extra.push(format!("Also proposed, not applied: {}", p.ignored.join(", "))); }
            }
        }
        _ => {}
    }
    let trusted = inv.trust.is_none() && !inv.from_me;
    // only the organizer cancels a meeting: the removal is offered when the sender is the
    // organizer of the stored events it removes and the message is verified as theirs
    let can_remove = inv.method == Method::Cancel && !inv.from_me && inv.cancel.as_ref().is_some_and(|p| p.removable() && p.from_organizer && trusted);
    if let (Method::Cancel, Some(plan), false) = (&inv.method, &inv.cancel, inv.from_me) {
        if plan.removal == invite::Removal::Outdated { extra.push("Your calendar has a newer version of this event than this cancellation.".into()); }
        else if let Some(n) = invite::cancel_notice(plan, trusted, inv.sender.as_deref().unwrap_or("")) { extra.push(n); }
    }
    // applying writes the attendee's proposal and sends it to every attendee as the organiser's:
    // only when the message is verified as that attendee's, as a removal needs (Bulwark asks no
    // more than that the sender is a participant)
    let can_apply = inv.method == Method::Counter && !inv.from_me && trusted && inv.proposal.as_ref().is_some_and(|p| p.can_apply());
    // a proposal that could be applied but is withheld says why
    if inv.method == Method::Counter && !can_apply && inv.proposal.as_ref().is_some_and(|p| p.can_apply()) {
        extra.push(if inv.from_me { "Not offered: you sent this message.".into() } else { "Not offered: this message isn't verified as the attendee's.".into() });
    }
    let tone = match &inv.trust { Some(_) if answerable || inv.method == Method::Cancel => "amber", _ => tone };
    if let Some((warn, t)) = &inv.trust { extra.insert(0, format!("{}{t}", if *warn { "Warning: " } else { "" })); }
    let busy = inv.step == Step::Busy;
    // a removal or proposal that went through is not offered again (Bulwark setCancelRemoval
    // none, setState parsed)
    let done = matches!(inv.step, Step::Done(_));
    // removing is asked about first, in the banner, as the phishing report and the unsubscribe
    // are (the app's own rule for what cannot be taken back; Bulwark removes at once)
    if can_remove && inv.step == Step::Confirm {
        detail = format!("{detail}  ·  {}", remove_question(inv));
    }
    let actions = if answerable {
        let b = |id: &str, label: &str, st: &str| if busy { act_off(id, label, 0) } else { act(id, label, if inv.status == st { 1 } else { 0 }) };
        vec![b("accepted", "Accept", "accepted"), b("tentative", "Maybe", "tentative"), b("declined", "Decline", "declined")]
    } else if can_remove && !done {
        match inv.step {
            // Cancel first: the press that asked lands on action 0 if it comes again (a double click)
            Step::Confirm => vec![act("keep", "Cancel", 0), act("confirm-remove", "Remove", 1)],
            Step::Busy => vec![act_off("remove", "Removing…", 0)],
            _ => vec![act("remove", "Remove from calendar", 0)],
        }
    } else if can_apply && !done {
        vec![if busy { act_off("apply", "Applying…", 1) } else { act("apply", "Apply proposed changes", 1) }]
    } else { vec![] };
    banner("invite", tone, "\u{E787}", kicker, title, &detail, &extra.join("  ·  "), actions)
}

/// What "Remove from calendar" asks before it removes: one occurrence, the whole series, or
/// the event. Nobody is told: the organiser cancelled it.
fn remove_question(inv: &Invite) -> &'static str {
    let series = inv.ev["recurrenceRules"].as_array().is_some_and(|r| !r.is_empty());
    match inv.cancel.as_ref().map(|p| &p.removal) {
        Some(invite::Removal::Exclude { .. }) => "Remove this occurrence from your calendar? Nobody is notified.",
        _ if series => "Remove the whole series from your calendar? Nobody is notified.",
        _ => "Remove it from your calendar? Nobody is notified.",
    }
}

// ---------------------------------------------------------------- what the banners do

/// A step of a banner changed (the banners are drawn again by the caller).
fn set_step(f: impl FnOnce(&mut State)) {
    ST.with(|s| f(&mut s.borrow_mut()));
}

/// Banner `b` of message `id` moved to `step` (UI thread; a worker's result hops here first).
/// False, and nothing changes, when `id` is no longer the open message (a late result for a
/// message the user left) or it shows no such banner; else draw the banners again.
pub fn set_banner_step(id: &str, b: Banner, step: Step) -> bool {
    if id.is_empty() || !is_open(id) { return false; }
    ST.with(|s| {
        let mut s = s.borrow_mut();
        let slot = match b {
            Banner::Unsubscribe if s.unsub.is_some() => &mut s.unsub_step,
            Banner::Receipt if s.mdn => &mut s.mdn_step,
            Banner::FullBody if s.trunc => &mut s.trunc_step,
            Banner::Invite => match s.invite.as_mut() {
                Some(i) => {
                    // a removal the calendar no longer allows (gone, or newer than the
                    // cancellation) is not offered again (Bulwark setCancelRemoval)
                    if let (Step::Failed(e), Method::Cancel, Some(p)) = (&step, &i.method, i.cancel.as_mut()) {
                        if let Some(r) = invite::removal_after_error(e) { p.removal = r; }
                    }
                    i.confirm_at = (step == Step::Confirm).then(std::time::Instant::now);
                    &mut i.step
                }
                None => return false,
            },
            _ => return false,
        };
        *slot = step;
        true
    })
}

/// The open message's invitation as the answer needs it: the event and the addresses it is
/// answered as (None: no invitation read).
pub fn invite_answer_input() -> Option<(Value, Vec<String>)> {
    ST.with(|s| s.borrow().invite.as_ref().filter(|i| !i.loading && i.error.is_none()).map(|i| (i.ev.clone(), i.mine.clone())))
}

/// Whether a press at `now` may confirm the open invitation's removal: it is asking, and the
/// press that asked was longer ago than `double_click` (a double click on "Remove from calendar"
/// is not a confirmation).
pub fn invite_confirm_ready(now: std::time::Instant, double_click: std::time::Duration) -> bool {
    ST.with(|s| s.borrow().invite.as_ref().is_some_and(|i| i.step == Step::Confirm && i.confirm_at.is_none_or(|t| now.saturating_duration_since(t) > double_click)))
}

/// The open message's cancellation or counter proposal as removing or applying it needs it:
/// the event the message carries, its sender, and the addresses of the login it came to.
pub fn invite_change_input() -> Option<(Value, Option<String>, Vec<String>)> {
    ST.with(|s| s.borrow().invite.as_ref().filter(|i| !i.loading && i.error.is_none() && matches!(i.method, Method::Cancel | Method::Counter))
        .map(|i| (i.ev.clone(), i.sender.clone(), i.mine.clone())))
}

/// The demo's invitation (no server) as a cancellation from its organiser or as a counter
/// proposal to an event the user organises (the automation's `invite-demo`), so their banners
/// and buttons can be seen. False when the open message has no invitation or is not the demo's.
pub fn demo_invite(kind: &str) -> bool {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        if s.client.is_some() { return false; }
        let Some(i) = s.invite.as_mut() else { return false };
        let organizer = invite::organizer(&i.ev).map(|o| o.1).filter(|e| !e.is_empty());
        i.step = Step::Idle;
        i.trust = None;
        i.from_me = false;
        match kind {
            "cancel" => {
                i.method = Method::Cancel;
                i.status.clear();
                i.sender = organizer.clone();
                i.cancel = Some(invite::CancelPlan { removal: invite::Removal::Delete(vec!["demo-invite".into()]), from_organizer: true, organizer });
                true
            }
            "counter" => {
                let at = |h: u32| i.ev["start"].as_str().and_then(crate::recurrence::parse_local).map(|d| d.date().and_hms_opt(h, 0, 0).unwrap_or(d));
                let (Some(from), Some(to)) = (at(10), at(14)) else { return false };
                let f = crate::cal_fmt::DateFmt::current();
                let span = |t: chrono::NaiveDateTime| format!("{} {}", f.day(t.date()), f.time_range(t, t + chrono::Duration::hours(1)));
                let mut patch = serde_json::Map::new();
                patch.insert("start".into(), json!(crate::recurrence::fmt_local(to)));
                i.method = Method::Counter;
                i.status.clear();
                i.organizer_me = true;
                i.sender = Some("ines@example.org".into());
                i.proposal = Some(invite::Proposal { id: "demo-invite".into(), patch, changes: vec![("Time".into(), span(from), span(to))],
                    ignored: vec![], from_participant: true, organizer_me: true, asked: None, occurrence: None });
                true
            }
            _ => false,
        }
    })
}

/// The open message as the reader state holds it.
pub fn open_message() -> Value { ST.with(|s| s.borrow().msg.clone()) }

/// "Dismiss" on the list banner: it goes for this message.
pub fn hide_unsubscribe() { set_step(|s| s.unsub_hidden = true); }

/// "Ignore" on the read-receipt banner: it goes for this message.
pub fn ignore_receipt() { set_step(|s| s.mdn = false); }

/// The shown message's row and the client that fetched it, even while another row is loading.
pub fn open_client() -> (String, Option<Arc<Client>>) {
    ST.with(|s| (s.borrow().id.clone(), s.borrow().client.clone()))
}

/// How "Unsubscribe" goes for the open message.
#[derive(Debug, PartialEq)]
pub enum UnsubHow {
    /// RFC 8058 one-click POST to this URL ([`one_click_post`]).
    Post(String),
    /// Open this page in the browser.
    Browser(String),
    /// Send this unsubscribe mail ([`send_unsubscribe`]).
    Mail { to: String, subject: Option<String>, body: Option<String> },
    /// Nothing can be done: why.
    Invalid(String),
}

/// How to unsubscribe from the open message's list: one click only when the sender's own aligned
/// DKIM signature vouches for the message; else, when the https link is an unvouched one-click
/// endpoint and a valid mailto exists, send the mail (opening a POST endpoint with GET often
/// fails: Bulwark #2211); else the page in the browser.
pub fn unsub_how() -> Option<UnsubHow> {
    let (unsub, id, m, c) = ST.with(|s| {
        let s = s.borrow();
        (s.unsub.clone(), s.id.clone(), s.msg.clone(), s.client.clone())
    });
    let un = unsub?;
    Some(unsub_how_for(&un, &id, &m, c.as_deref()))
}

fn unsub_how_for(un: &Unsub, id: &str, m: &Value, c: Option<&Client>) -> UnsubHow {
    let trust = c.map(|c| trust_of(id, m, c)).unwrap_or_default();
    let mailto = || un.mailto.as_deref().filter(|u| valid_unsub_url(u)).and_then(unsubscribe_mailto);
    if un.prefers_http() {
        let url = un.http.clone().unwrap_or_default();
        if !valid_unsub_url(&url) { UnsubHow::Invalid("The link is not a web address.".into()) }
        else if un.one_click && dkim_pass(&trust, m["from"][0]["email"].as_str().unwrap_or("")) { UnsubHow::Post(url) }
        else if un.one_click {
            match mailto() {
                Some((to, subject, body)) => UnsubHow::Mail { to, subject, body },
                None => UnsubHow::Browser(url),
            }
        } else { UnsubHow::Browser(url) }
    } else {
        match mailto() {
            Some((to, subject, body)) => UnsubHow::Mail { to, subject, body },
            None => UnsubHow::Invalid("The unsubscribe address is not valid.".into()),
        }
    }
}

/// Send the unsubscribe mail for message `m` from the identity the newsletter reached (blocking).
pub fn send_unsubscribe(c: &Client, m: &Value, to: String, subject: Option<String>, body: Option<String>) -> Result<(), String> {
    let from = c.identities().ok().and_then(|ids| crate::mdn::pick_identity(&ids, m).and_then(|i| i["email"].as_str().map(String::from))).unwrap_or_default();
    let o = crate::jmap::Outgoing { from, to, subject: subject.unwrap_or_else(|| "Unsubscribe".into()), text: body.unwrap_or_default(), ..Default::default() };
    c.send_message(&o).map(|_| ())
}

/// "Load full message" (blocking): the whole body of message `m` (row `id`), cid images inlined,
/// prepared (joined once, sanitised) off the UI thread.
pub fn fetch_full_body(c: &Client, id: &str, m: &Value) -> Result<(Value, crate::Prepared), String> {
    let (values, keywords) = c.refetch_body_values(crate::unified::real_id(id))?;
    let mut m = m.clone();
    // An explicit reload is a new read. Its authoritative policy may supersede
    // the old server snapshot, while the window retains its own local block.
    if keywords.as_object().is_some_and(|map| map.get("$phishing").is_none_or(Value::is_boolean)) {
        if let Some(previous) = m["keywords"].as_object_mut() { previous.remove("$phishing"); }
    }
    crate::jmap::apply_refetched_bodies(&mut m, values, keywords);
    crate::inline_cid_images(c, &mut m);
    let prepared = crate::prepare_message_body(&m);
    Ok((m, prepared))
}

pub(crate) fn full_body_current(prepared: crate::Prepared, message: &Value, allow: bool, carried: bool) -> crate::Current {
    crate::current_for(prepared, allow, crate::ui::actions::links_off_at_open(message, carried))
}

#[cfg(test)]
#[test]
fn load_full_message_uses_the_new_verdict_and_keeps_it_when_reopened() {
    let original = serde_json::json!({"id":"long","keywords":{"$seen":true},"htmlBody":[{"partId":"1","type":"text/html"}],
        "bodyValues":{"1":{"value":"cut","isTruncated":true}}});
    let client = Client::fake("https://reader-policy.example.test", "a", &[], |calls| {
        let call = &calls[0];
        assert_eq!(call[0], "Email/get");
        assert_eq!(call[1]["properties"], serde_json::json!(["id","bodyValues","keywords"]));
        Ok(vec![serde_json::json!([call[0], {"accountId":"a","list":[{"id":"long","keywords":{"$phishing":true},
            "bodyValues":{"1":{"value":"<a href=\"https://example.test\">Full body</a>"}}}]}, call[2]])])
    });
    assert!(!crate::ui::actions::links_off_at_open(&original, false));
    let (full, prepared) = fetch_full_body(&client, "long", &original).unwrap();
    let page = full_body_current(prepared, &full, false, false);
    assert!(page.links_off && page.sanitized.is_none());
    let rendered = crate::shown_body(&page, false);
    assert!(rendered.contains("Full body") && !rendered.contains("href="), "{rendered}");
    let mut cache = crate::bodycache::BodyCache::default();
    cache.put("a", "long", original);
    cache.set_bodies("a", "long", &full);
    let reopened = cache.get("a", "long").unwrap();
    assert_eq!(reopened["keywords"]["$phishing"], true);
    assert!(reopened["bodyValues"]["1"]["value"].as_str().unwrap().contains("Full body"));
    let page = full_body_current(crate::prepare_message_body(&reopened), &reopened, false, false);
    assert!(page.links_off && page.sanitized.is_none());
}

/// The whole body of the open message arrived: a reopen from the cache gets it too, already
/// prepared, and the long-message notice goes when nothing is cut any more (UI thread).
pub fn full_body_loaded(c: &Client, id: &str, m: Value, prepared: crate::Prepared) {
    if !is_open(id) { return; }
    crate::CUR_MSG.with(|x| if let Some((cm, _)) = x.borrow_mut().as_mut() { Arc::make_mut(cm)["bodyValues"] = m["bodyValues"].clone(); });
    crate::bodycache::with(|b| { b.set_bodies(&c.account_scope(), id, &m); b.put_prepared(&c.account_scope(), id, std::sync::Arc::new(prepared)); });
    set_step(|s| { s.trunc = displayed_truncated(&m); s.trunc_step = Step::Idle; s.msg = m; });
}

/// The message source (blocking): its text and the raw bytes (Save .eml writes those, so an
/// 8-bit message stays byte-identical for its signatures).
pub fn fetch_source(c: &Client, blob: &str) -> Result<(String, Arc<Vec<u8>>), String> {
    c.download(blob, "message.eml", "message/rfc822").map(|b| (String::from_utf8_lossy(&b).to_string(), Arc::new(b)))
}

/// The page the source view shows (the first SOURCE_DISPLAY_LIMIT bytes), and whether it is cut.
pub fn source_page(full: &str) -> (String, String, bool) {
    let (shown, cut) = source_shown(full);
    let html = format!("<pre style=\"font-family:Consolas,'Cascadia Mono',monospace;font-size:12px;white-space:pre-wrap;word-break:break-all;margin:0\">{}</pre>", crate::esc(shown));
    (html, shown.to_string(), cut)
}

/// The source view opens for message `id`, keeping `stash` (the message's own body) to go back to.
/// A second "View source" keeps the body stashed the first time.
pub fn source_opened(id: &str, raw: Arc<Vec<u8>>, full: String, cut: bool, stash: Option<crate::Current>) -> bool {
    if !is_open(id) { return false; }
    ST.with(|s| {
        let mut s = s.borrow_mut();
        let stash = match std::mem::take(&mut s.view) { View::Source { stash: old, .. } => old, _ => stash };
        s.view = View::Source { raw, full, cut, stash };
    });
    true
}

/// The source view closes: the body it stashed, with its links off when the message was reported
/// as phishing meanwhile (`links_off`: the shown copy had them off). None: not in the source view.
pub fn close_source(links_off: bool) -> Option<Option<crate::Current>> {
    let view = ST.with(|s| std::mem::take(&mut s.borrow_mut().view));
    match view {
        View::Source { stash, .. } => {
            let links_off = ST.with(|s| crate::ui::actions::links_off_at_open(&s.borrow().msg, links_off));
            Some(crate::restore_stashed(stash, links_off))
        }
        other => { ST.with(|s| s.borrow_mut().view = other); None }
    }
}

/// The text of the source view (Copy source).
pub fn source_text() -> String {
    ST.with(|s| if let View::Source { full, .. } = &s.borrow().view { full.clone() } else { String::new() })
}

// ---------------------------------------------------------------- attached messages

/// Open an attached message (message/rfc822 or .eml) in the reader with Email/parse.
pub fn is_message_attachment(a: &Value) -> bool {
    let t = a["type"].as_str().unwrap_or("").to_ascii_lowercase();
    t == "message/rfc822" || t == "message/global" || a["name"].as_str().is_some_and(|n| n.to_lowercase().ends_with(".eml"))
}

/// Read an attached message (blocking): Email/parse, cid images inlined, the body prepared.
pub fn fetch_eml(c: &Client, blob: &str) -> Result<(Value, crate::Prepared), String> {
    parse_eml(c, blob).map(|mut m| {
        crate::inline_cid_images(c, &mut m);
        crate::tnef::expand_message(c, &mut m);
        let prepared = crate::prepare_message_body(&m);
        (m, prepared)
    })
}

/// Email/parse of a message blob (RFC 8621 §4.9) with what the reader shows.
pub fn parse_eml(c: &Client, blob: &str) -> Result<Value, String> { parse_eml_in(c, &c.account, blob) }

/// Email/parse of a blob of account `acc` (a .eml in Files, src/files_view.rs).
pub fn parse_eml_in(c: &Client, acc: &str, blob: &str) -> Result<Value, String> {
    parse_eml_limited(c, acc, blob, crate::jmap::TRUNCATED_BODY_REFETCH_MAX_BYTES, true)
}

pub fn parse_eml_preview(c: &Client, acc: &str, blob: &str) -> Result<Value, String> {
    parse_eml_limited(c, acc, blob, crate::files_view::TEXT_SHOW_BYTES as u64, false)
}

fn parse_eml_limited(c: &Client, acc: &str, blob: &str, limit: u64, full_header: bool) -> Result<Value, String> {
    let mut properties = json!(["size", "sentAt", "from", "to", "cc", "subject", "textBody", "htmlBody", "bodyValues", "attachments"]);
    if full_header {
        properties.as_array_mut().unwrap().extend(["bcc", "replyTo", "preview", "hasAttachment", "messageId",
            "inReplyTo", "references", "headers", "blobId"].into_iter().map(Value::from));
    }
    let r = c.call(json!([["Email/parse", {"accountId": acc, "blobIds": [blob],
        "properties": properties,
        "bodyProperties": crate::jmap::BODY_PROPERTIES,
        "fetchTextBodyValues": true, "fetchHTMLBodyValues": true, "maxBodyValueBytes": limit}, "p"]]))?;
    if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
    if r[0][1]["notParsable"].as_array().is_some_and(|a| a.iter().any(|x| x == blob)) { return Err("The attachment is not a readable message.".into()); }
    let mut m = r[0][1]["parsed"][blob].clone();
    if !m.is_object() { return Err("The attachment is not a readable message.".into()); }
    // a message read from a file has no place in the account: no id, keywords or mailboxes
    m["receivedAt"] = m["sentAt"].clone();
    // `$imported`: the server never checked it, so its own headers are never trusted
    m["keywords"] = json!({"$seen": true, "$imported": true});
    Ok(m)
}

/// The header an attached message shows (its sender's names as written: no "me", no server vouches
/// for it, so no avatar host).
pub fn parsed_header(m: &Value) -> crate::msgload::Header {
    let from = mail::sender(m);
    let names = |k: &str| m[k].as_array().map(|a| a.iter().map(|x| x["name"].as_str().filter(|n| !n.is_empty()).or(x["email"].as_str()).unwrap_or("").to_string()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let mut to = names("to");
    let cc = names("cc");
    if !cc.is_empty() { to = format!("{to}  ·  Cc: {cc}"); }
    let subject = m["subject"].as_str().unwrap_or("").to_string();
    let hide_inline = crate::settings::bool_pref("hideInlineImageAttachments", true);
    let atts: Vec<Value> = crate::tnef::shown_attachments(m).as_array().cloned().unwrap_or_default().into_iter().filter(|a| !(hide_inline && mail::is_inline_image(a))).collect();
    let att_rows = atts.iter().enumerate().map(|(i, a)| crate::msgload::Att {
        name: a["name"].as_str().unwrap_or("attachment").into(), size: crate::human_size(a["size"].as_u64().unwrap_or(0)), index: i as i32,
    }).collect();
    crate::msgload::Header {
        email: m["from"][0]["email"].as_str().unwrap_or("").to_string(),
        from,
        to,
        subject: if subject.is_empty() { "(no subject)".into() } else { subject },
        date: mail::parse_time(&m["sentAt"]).map(|t| crate::settings::long_stamp(&t)).unwrap_or_default(),
        flagged: false,
        atts,
        att_rows,
        thread_id: None,
        thread: vec![],
    }
}

/// An attached message is shown in the reader: the banner offers the way back.
pub fn eml_opened(subject: &str) {
    ST.with(|s| s.borrow_mut().view = View::Eml { subject: subject.to_string() });
}

// ---------------------------------------------------------------- saving

/// Save the open message as .eml at `path` (blocking): the bytes the source view already holds,
/// or a download of `blob`.
pub fn save_eml_to(c: &Client, blob: &str, name: &str, raw: Option<Arc<Vec<u8>>>, path: &std::path::Path) -> Result<(), String> {
    match raw { Some(t) => Ok(t.to_vec()), None => c.download(blob, name, "message/rfc822") }
        .and_then(|b| std::fs::write(path, b).map_err(|e| e.to_string()))
}

/// The raw bytes the source view holds, if it is open.
pub fn source_raw() -> Option<Arc<Vec<u8>>> {
    ST.with(|s| if let View::Source { raw, .. } = &s.borrow().view { Some(raw.clone()) } else { None })
}

/// Download every listed attachment into one zip at `path` (Bulwark handleDownloadAllAttachments;
/// blocking): a failed attachment is left out and counted, the rest still bundle. Returns what
/// to tell the user.
/// `Ok`: all of it was saved; `Err`: why not, or what was left out.
pub fn download_all_to(c: &Client, atts: &[Value], path: &std::path::Path) -> Result<String, String> {
    let names = crate::zip::unique_names(&atts.iter().map(crate::attachments::copy_name).collect::<Vec<_>>(), "attachment");
    let mut entries = vec![];
    // each winmail.dat is downloaded and decoded once for all of its files
    let mut batch = crate::tnef::Batch::default();
    for (a, name) in atts.iter().zip(names) {
        if let Ok(data) = batch.fetch(c, a) {
            entries.push(crate::zip::Entry { name, data });
        }
    }
    let omitted = atts.len() - entries.len();
    let res = if entries.is_empty() { Err("Nothing could be downloaded.".to_string()) } else {
        crate::zip::build(&entries, chrono::Local::now().naive_local()).and_then(|z| crate::platform::save_from_internet(path, &z).map_err(|e| e.to_string()))
    };
    let file = path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
    match res {
        Ok(()) if omitted > 0 => Err(format!("Saved {file}. {omitted} attachment{} could not be added.", if omitted == 1 { "" } else { "s" })),
        Ok(()) => Ok(format!("Saved {file}")),
        Err(e) => Err(format!("Could not download the attachments: {e}")),
    }
}

/// The Files account, its draft-18 shape and its own folders (hidden ones and the trash left
/// out), for "Save to Files" (blocking).
pub fn load_files(c: &Client) -> Result<(String, bool, Vec<(String, String, i32)>), String> {
    let acc = c.account_for(FILES_CAP);
    let draft = c.session["accounts"][&acc]["accountCapabilities"][FILES_CAP].get("supportedNodeTypes").is_some()
        || c.session["capabilities"][FILES_CAP].get("supportedNodeTypes").is_some();
    let nodes = c.query_all("FileNode/query", &acc, json!({})).and_then(|ids| {
        let ids: Vec<Value> = ids.into_iter().collect();
        c.get_all("FileNode/get", &acc, &ids, Some(&json!(["id", "parentId", "name", "nodeType", "@type", "blobId"])))
    })?;
    Ok((acc, draft, folder_tree(&nodes)))
}

/// The Files folders of the open message `id` arrived (UI thread).
pub fn files_loaded(id: &str, res: Result<(String, bool, Vec<(String, String, i32)>), String>) {
    if !is_open(id) { return; }
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.files_loading = false;
        if let Ok(f) = res { s.files = Some(f); }
    });
}

/// The Files folders loaded for the open message, if any.
pub fn files() -> Option<(String, bool, Vec<(String, String, i32)>)> { ST.with(|s| s.borrow().files.clone()) }

fn is_dir(n: &Value) -> bool {
    match n["nodeType"].as_str().or(n["@type"].as_str().map(|t| match t { "Directory" => "directory", "File" => "file", _ => "other" })) {
        Some(t) => t == "directory",
        None => n["blobId"].is_null(),
    }
}

/// Own folders in tree order (id, name, depth), skipping hidden folders and everything in them.
pub fn folder_tree(nodes: &[Value]) -> Vec<(String, String, i32)> {
    let dirs: Vec<&Value> = nodes.iter().filter(|n| is_dir(n)).collect();
    let mut out = vec![];
    fn add(dirs: &[&Value], parent: Option<&str>, depth: i32, out: &mut Vec<(String, String, i32)>) {
        let mut kids: Vec<&&Value> = dirs.iter().filter(|n| n["parentId"].as_str().filter(|p| !p.is_empty()) == parent).collect();
        kids.sort_by_key(|n| n["name"].as_str().unwrap_or("").to_lowercase());
        for k in kids {
            let name = k["name"].as_str().unwrap_or("");
            if name.starts_with('.') || depth > 20 { continue; }
            let id = k["id"].as_str().unwrap_or("").to_string();
            out.push((id.clone(), name.to_string(), depth));
            add(dirs, Some(&id), depth + 1, out);
        }
    }
    add(&dirs, None, 0, &mut out);
    out
}

/// The Blob/copy (RFC 8620 §6.3) that brings a blob from the mail account into the Files
/// account; None when they are the same account.
pub fn blob_copy_request(from: &str, to: &str, blob: &str) -> Option<Value> {
    (from != to).then(|| json!([["Blob/copy", {"fromAccountId": from, "accountId": to, "blobIds": [blob]}, "b"]]))
}

/// The new blob id from a Blob/copy response (a method error or notCopied is an error).
pub fn copied_blob(r: &Value, blob: &str) -> Result<String, String> {
    if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
    r[0][1]["copied"][blob].as_str().map(String::from).ok_or_else(|| crate::jmap::set_error(&r[0][1]["notCopied"][blob]))
}

/// How a blob of one account reaches another.
#[derive(Debug, PartialEq)]
pub enum Carry {
    /// The same account: the blob id as it is.
    Same,
    /// Another account of the same login: Blob/copy (RFC 8620 §6.3).
    Copy,
    /// Another login: downloaded through its own login, uploaded through the other.
    Transfer,
}

/// How a blob of account `from.1` (login `from.0`) reaches account `to.1` (login `to.0`). A
/// login is identified by the bound LoginId.
pub fn carry_plan(from: (&str, &str), to: (&str, &str)) -> Carry {
    if from.0 != to.0 { Carry::Transfer } else if from.1 != to.1 { Carry::Copy } else { Carry::Same }
}

/// Attachment `a` of a message read through `from` (the message's own client: its login and
/// account) as a blob of account `to_acc` reached through `to` (blocking). A file inside a
/// winmail.dat is decoded from its parent and uploaded.
pub fn carry_blob(from: &Client, to: &Client, to_acc: &str, a: &Value) -> Result<String, String> {
    let mime = a["type"].as_str().filter(|t| !t.is_empty()).unwrap_or("application/octet-stream");
    if a.get("tnef").is_some() || a.get("smime").is_some() {
        return to.upload_to(to_acc, crate::tnef::fetch(from, a)?, mime).map(|u| u.0);
    }
    let blob = a["blobId"].as_str().filter(|b| !b.is_empty()).ok_or("The attachment has no content.")?;
    match carry_plan((from.login_key(), &from.account), (to.login_key(), to_acc)) {
        Carry::Same => Ok(blob.to_string()),
        Carry::Copy => {
            let req = blob_copy_request(&from.account, to_acc, blob).ok_or("The attachment could not be copied.")?;
            copied_blob(&Value::Array(to.call(req)?), blob)
        }
        Carry::Transfer => {
            let name = a["name"].as_str().unwrap_or("attachment");
            to.upload_to(to_acc, from.download(blob, name, mime)?, mime).map(|u| u.0)
        }
    }
}

/// File attachment `a` of a message read through `from` (its own client) into a Files folder of
/// `c`'s login (blocking): by blob id when it can be ([`carry_blob`]). `files`: the Files account
/// and its draft-18 shape; `parent`: the folder (None: My files).
pub fn save_to_files(c: &Client, from: &Client, a: &Value, files: (&str, bool), parent: Option<&str>) -> Result<(), String> {
    let (acc, draft) = files;
    let name = a["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or("attachment").to_string();
    let mime = a["type"].as_str().unwrap_or("application/octet-stream").to_string();
    let blob = carry_blob(from, c, acc, a)?;
    let node = file_node(draft, parent, &name, &blob, &mime);
    let r = c.call(json!([["FileNode/set", {"accountId": acc, "onExists": "rename", "create": {"n": node}}, "s"]]))?;
    if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
    r[0][1]["created"]["n"]["id"].as_str().map(|_| ()).ok_or_else(|| crate::jmap::set_error(&r[0][1]["notCreated"]["n"]))
}

/// A FileNode create object in the server's shape (Stalwart 0.16 or draft 18 / 1.0).
pub fn file_node(draft: bool, parent: Option<&str>, name: &str, blob: &str, mime: &str) -> Value {
    let p = parent.map(|p| json!(p)).unwrap_or(Value::Null);
    if draft { json!({"@type": "File", "parentId": p, "name": name, "blobId": blob, "mediaType": mime}) }
    else { json!({"parentId": p, "name": name, "blobId": blob, "type": mime}) }
}

// ---------------------------------------------------------------- rules from a message

/// What rules can be made from the open message: None when its account takes no rules.
pub fn rule_subject() -> Option<crate::quick_rules::Subject> {
    let (m, id, c) = ST.with(|s| (s.borrow().msg.clone(), s.borrow().id.clone(), s.borrow().client.clone()));
    rule_subject_of(&m, &id, c.as_deref())
}

/// [`rule_subject`] for message `m` (list row `id`) read through its own client `c`: a card of the
/// open conversation as well as the open message.
pub fn rule_subject_of(m: &Value, id: &str, c: Option<&Client>) -> Option<crate::quick_rules::Subject> {
    if m.is_null() || mail::shared_account(id).is_some() { return None; }
    let c = c.filter(|c| c.has(SIEVE_CAP))?;
    let mut mine = if c.login_key() == mail::view_login() { crate::my_addrs_cached() } else { Vec::new() };
    mine.push(c.username.clone());
    mine.extend(crate::other_addresses::for_login(c.login_key()));
    Some(crate::quick_rules::subject_of(m, &mine))
}

/// (id, name, parentId, role) of the account's folders.
pub fn folder_rows() -> Vec<(String, String, Option<String>, String)> {
    mail::mailboxes().iter().map(|m| (m["id"].as_str().unwrap_or("").to_string(), m["name"].as_str().unwrap_or("").to_string(),
        m["parentId"].as_str().map(String::from), m["role"].as_str().unwrap_or("").to_string())).collect()
}

pub fn junk_folder() -> Option<crate::quick_rules::Folder> {
    let rows = folder_rows();
    rows.iter().find(|f| f.3 == "junk").map(|f| crate::quick_rules::Folder { id: f.0.clone(), path: crate::quick_rules::sieve_path(&rows, &f.0), name: f.1.clone() })
}

// ---------------------------------------------------------------- automation (testing only)

#[cfg(test)]
#[path = "reader_live_tests.rs"]
mod live_tests;

/// Banners as text, for the automation probe `rx-banners`.
pub fn probe() -> String {
    let v = current_banners();
    let rows: Vec<Value> = v.iter().map(|b| json!({"id": b.id, "tone": b.tone, "kicker": b.kicker, "title": b.title,
        "detail": b.detail, "extra": b.extra,
        "actions": b.actions.iter().map(|a| format!("{}{}", a.label, if a.enabled { "" } else { " (off)" })).collect::<Vec<_>>()})).collect();
    json!({"id": ST.with(|s| s.borrow().id.clone()), "banners": rows}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_that_is_going_away_cannot_be_acted_on() {
        // A is on screen with everything that can act on it; opening B (which must be fetched)
        // takes that away at once, so a late "Load full body" or "View source" result for A —
        // and its unsubscribe, receipt, invitation banners — find nothing to act on
        ST.with(|s| *s.borrow_mut() = State {
            id: "a".into(),
            msg: json!({"subject": "A", "blobId": "b1"}),
            unsub: Some(Unsub { http: Some("https://list.example/u".into()), mailto: None, one_click: false }),
            mdn: true,
            view: View::Source { raw: Arc::new(vec![1]), full: "raw".into(), cut: false, stash: None },
            ..Default::default()
        });
        assert!(is_open("a"));
        let shown = ST.with(|s| banners(&s.borrow()));
        assert!(!shown.is_empty(), "A shows its banners");
        detach();
        assert!(!is_open("a"), "nothing is open: a late result for A is dropped");
        ST.with(|s| {
            let s = s.borrow();
            assert!(s.msg.is_null() && s.client.is_none() && s.unsub.is_none() && !s.mdn);
            assert!(matches!(&s.view, View::Message), "the source view goes with it");
        });
        let left = ST.with(|s| banners(&s.borrow()));
        assert!(left.is_empty(), "no banner of A is left to click");
    }

    #[test]
    fn a_list_message_has_a_header_link_not_a_banner() {
        ST.with(|s| *s.borrow_mut() = State {
            id: "a".into(),
            msg: json!({"subject": "A"}),
            unsub: Some(Unsub { http: None, mailto: Some("mailto:leave@list.example".into()), one_click: false }),
            ..Default::default()
        });
        assert!(ST.with(|s| banners(&s.borrow())).is_empty(), "idle: no banner");
        assert_eq!(unsub_link().as_deref(), Some("Sends an unsubscribe email to leave@list.example"));
        // the confirm step is a banner and the link steps aside; done is said by a toast only
        assert!(set_banner_step("a", Banner::Unsubscribe, Step::Confirm));
        assert_eq!(ST.with(|s| banners(&s.borrow())).len(), 1);
        assert_eq!(unsub_link(), None);
        assert!(set_banner_step("a", Banner::Unsubscribe, Step::Done("Unsubscribed from X.".into())));
        assert!(ST.with(|s| banners(&s.borrow())).is_empty());
        assert_eq!(unsub_link(), None);
        detach();
    }

    #[test]
    fn a_late_banner_step_for_another_message_is_dropped() {
        ST.with(|s| *s.borrow_mut() = State {
            id: "a".into(),
            unsub: Some(Unsub { http: Some("https://list.example/u".into()), mailto: None, one_click: false }),
            mdn: true,
            ..Default::default()
        });
        assert!(set_banner_step("a", Banner::Unsubscribe, Step::Busy));
        assert!(set_banner_step("a", Banner::Receipt, Step::Done("Sent".into())));
        assert_eq!(ST.with(|s| (s.borrow().unsub_step.clone(), s.borrow().mdn_step.clone())), (Step::Busy, Step::Done("Sent".into())));
        // no such banner on this message, and a message that is not open any more
        assert!(!set_banner_step("a", Banner::FullBody, Step::Busy));
        assert!(!set_banner_step("a", Banner::Invite, Step::Busy));
        assert!(!set_banner_step("b", Banner::Unsubscribe, Step::Failed("x".into())));
        assert_eq!(ST.with(|s| s.borrow().unsub_step.clone()), Step::Busy);
        detach();
        assert!(!set_banner_step("a", Banner::Unsubscribe, Step::Idle));
    }

    #[test]
    fn a_cancellation_is_removed_after_its_banner_asks_and_a_proposal_is_applied_once() {
        let ev = json!({"uid": "u1", "title": "Design review", "start": "2026-12-03T10:00:00", "duration": "PT1H",
            "participants": {"o": {"name": "Delia", "email": "delia@example.org", "roles": {"owner": true}}}});
        let m = json!({"id": "m1", "from": [{"email": "delia@example.org"}], "headers": []});
        loaded_offline(&m, "m1", Some(ev));
        let ids = || current_banners().into_iter().find(|b| b.id == "invite").map(|b| b.actions.iter().map(|a| a.id.clone()).collect::<Vec<_>>()).unwrap_or_default();
        let detail = || current_banners().into_iter().find(|b| b.id == "invite").map(|b| b.detail).unwrap_or_default();
        assert_eq!(ids(), ["accepted", "tentative", "declined"]);
        // the organiser cancelled it: Remove from calendar, asked in the banner first
        assert!(demo_invite("cancel"));
        assert_eq!(ids(), ["remove"]);
        assert!(set_banner_step("m1", Banner::Invite, Step::Confirm));
        // Cancel takes the place the asking button had (action 0): a second press lands on it
        assert_eq!(ids(), ["keep", "confirm-remove"]);
        // a confirm inside the double-click time of the press that asked is refused, a later one counts
        let dc = std::time::Duration::from_millis(500);
        let now = std::time::Instant::now();
        assert!(!invite_confirm_ready(now, dc), "the same double click");
        assert!(invite_confirm_ready(now + std::time::Duration::from_millis(600), dc));
        assert!(detail().contains("Remove it from your calendar? Nobody is notified."));
        assert!(set_banner_step("m1", Banner::Invite, Step::Done("Removed from your calendar.".into())));
        assert!(ids().is_empty(), "done: not offered again");
        // the calendar no longer has it: the removal is not offered again either
        assert!(demo_invite("cancel"));
        assert!(set_banner_step("m1", Banner::Invite, Step::Failed(invite::ERR_GONE.into())));
        assert!(ids().is_empty() && detail().contains(invite::ERR_GONE));
        // another error leaves the button for a retry
        assert!(demo_invite("cancel"));
        assert!(set_banner_step("m1", Banner::Invite, Step::Failed("The server is busy.".into())));
        assert_eq!(ids(), ["remove"]);
        assert!(!invite_confirm_ready(now + std::time::Duration::from_millis(600), dc), "not asking any more");
        // a counter proposal to the user's event: Apply proposed changes, then nothing
        assert!(demo_invite("counter"));
        assert_eq!(ids(), ["apply"]);
        // not when the message is not verified as the attendee's, nor when the user sent it
        let with = |f: &dyn Fn(&mut Invite)| ST.with(|s| f(s.borrow_mut().invite.as_mut().unwrap()));
        with(&|i| i.trust = Some((true, "This message could not be verified.".into())));
        assert!(ids().is_empty(), "an unverified proposal is not applied");
        assert!(current_banners().iter().any(|b| b.extra.contains("Not offered: this message isn't verified as the attendee's.")), "and it says why");
        with(&|i| { i.trust = None; i.from_me = true; });
        assert!(ids().is_empty(), "the user's own message");
        assert!(current_banners().iter().any(|b| b.extra.contains("Not offered: you sent this message.")));
        with(&|i| { i.from_me = false; i.proposal.as_mut().unwrap().ignored = vec!["Title".into(), "Location".into()]; });
        assert_eq!(ids(), ["apply"]);
        assert!(current_banners().iter().any(|b| b.extra.contains("Also proposed, not applied: Title, Location")));
        assert!(current_banners().iter().any(|b| b.extra.contains("Time: ")), "what it changes is listed");
        assert!(set_banner_step("m1", Banner::Invite, Step::Busy));
        assert!(current_banners().iter().any(|b| b.actions.iter().any(|a| a.id == "apply" && !a.enabled)));
        assert!(set_banner_step("m1", Banner::Invite, Step::Done("Proposed changes applied.".into())));
        assert!(ids().is_empty());
        assert!(!demo_invite("nonsense"));
        detach();
        assert!(!demo_invite("cancel"), "no invitation open");
    }

    /// Against the local Stalwart: bob mails alice a real iTIP COUNTER for her meeting (a
    /// whole attendee list in it, Carol's acceptance first); alice's reader reads it as it reads
    /// any message (`loaded`, `load_invite`, `invite_loaded`), its banner offers Apply, and the
    /// banner's own call applies the time only. Everything of the test is removed at the end.
    /// `cargo test live_counter_banner -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_counter_banner() {
        let url = "http://localhost:18090";
        let alice = Arc::new(Client::connect(url, "alice@barbican.test", "alice-pw-1234").expect("alice signs in"));
        let bob = Arc::new(Client::connect(url, "bob@barbican.test", "bob-pw-1234").expect("bob signs in"));
        let tag = format!("v31cnt-{}", chrono::Utc::now().timestamp_millis());
        let subject = format!("Counter probe {tag}");
        let tz = crate::platform::local_tz();
        let cal = crate::calendar::fetch_all(&alice).unwrap();
        let target = cal.cals.iter().find(|x| x["isDefault"] == true).or(cal.cals.first()).and_then(|x| x["id"].as_str()).unwrap().to_string();
        let acc = alice.account_for(crate::calendar::CAL);
        let people = json!({
            "a": {"@type": "Participant", "name": "Alice", "email": "alice@barbican.test", "calendarAddress": "mailto:alice@barbican.test", "roles": {"owner": true, "attendee": true}, "participationStatus": "accepted"},
            "c": {"@type": "Participant", "name": "Carol", "email": "carol@barbican.test", "calendarAddress": "mailto:carol@barbican.test", "roles": {"attendee": true}, "participationStatus": "accepted"},
            "b": {"@type": "Participant", "name": "Bob", "email": "bob@barbican.test", "calendarAddress": "mailto:bob@barbican.test", "roles": {"attendee": true}, "participationStatus": "accepted"}});
        let uid = format!("{tag}@barbican.test");
        crate::cal_editor::create(&alice, &acc, json!({"@type": "Event", "uid": uid, "title": format!("Counter probe {tag}"), "start": "2030-07-02T10:00:00", "duration": "PT1H", "timeZone": tz,
            "calendarIds": {crate::calendar::server_ref(&alice, &target).1: true}, "participants": people}), false).expect("alice's meeting");
        // bob's COUNTER: 14:00 instead of 10:00, and a new title (not to be applied)
        let ics = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//mdmail live test//EN\r\nMETHOD:COUNTER\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20300601T090000Z\r\nSEQUENCE:0\r\nSUMMARY:Renamed by bob\r\nDTSTART;TZID={tz}:20300702T140000\r\nDTEND;TZID={tz}:20300702T150000\r\nORGANIZER;CN=Alice:mailto:alice@barbican.test\r\nATTENDEE;CN=Carol;PARTSTAT=ACCEPTED:mailto:carol@barbican.test\r\nATTENDEE;CN=Bob;PARTSTAT=ACCEPTED:mailto:bob@barbican.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
        let raw = format!("From: Bob <bob@barbican.test>\r\nTo: Alice <alice@barbican.test>\r\nSubject: {subject}\r\nMessage-ID: <{tag}@barbican.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n--b1\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nCould we meet at 14:00 instead?\r\n--b1\r\nContent-Type: text/calendar; charset=utf-8; method=COUNTER\r\n\r\n{ics}--b1--\r\n");
        // sent from bob's account, as any mail (to @barbican.test only)
        let roles = bob.role_ids().expect("bob's folders");
        let (drafts, sent) = (roles["drafts"].clone(), roles["sent"].clone());
        let (blob, _) = bob.upload_to(&bob.account, raw.into_bytes(), "message/rfc822").expect("upload");
        let ident = bob.call(json!([["Identity/get", {"accountId": bob.account_for("urn:ietf:params:jmap:submission")}, "i"]])).unwrap()[0][1]["list"][0]["id"].as_str().unwrap().to_string();
        let r = bob.call(json!([["Email/import", {"accountId": bob.account, "emails": {"e": {"blobId": blob, "mailboxIds": {drafts.clone(): true}, "keywords": {"$draft": true}}}}, "m"]])).unwrap();
        let eid = r[0][1]["created"]["e"]["id"].as_str().expect("imported").to_string();
        let r = bob.call(json!([["EmailSubmission/set", {"accountId": bob.account_for("urn:ietf:params:jmap:submission"), "create": {"s": {"emailId": eid, "identityId": ident}},
            "onSuccessUpdateEmail": {"#s": {format!("mailboxIds/{drafts}"): null, format!("mailboxIds/{sent}"): true, "keywords/$draft": null}}}, "s"]])).unwrap();
        eprintln!("  bob sent: {}", r[0][1]["created"]["s"].is_object());
        // alice's Inbox gets it
        let find = |c: &Client| -> Vec<Value> {
            let r = c.call(json!([["Email/query", {"accountId": c.account, "filter": {"subject": tag.clone()}}, "q"],
                ["Email/get", {"accountId": c.account, "#ids": {"resultOf": "q", "name": "Email/query", "path": "/ids"},
                    "properties": ["id", "threadId", "mailboxIds", "keywords", "from", "to", "subject", "receivedAt", "headers", "attachments", "textBody", "htmlBody"]}, "g"]])).unwrap();
            r[1][1]["list"].as_array().cloned().unwrap_or_default()
        };
        let mut got = vec![];
        for _ in 0..40 { got = find(&alice); if !got.is_empty() { break; } std::thread::sleep(std::time::Duration::from_millis(250)); }
        let mut failures: Vec<String> = vec![];
        let mut check = |ok: bool, what: &str| { eprintln!("{} {what}", if ok { "PASS" } else { "FAIL" }); if !ok { failures.push(what.to_string()); } };
        check(got.len() == 1, &format!("counter: alice received bob's message ({})", got.len()));
        if let Some(m) = got.first().cloned() {
            let id = m["id"].as_str().unwrap().to_string();
            // the reader, as when alice opens it
            let f = loaded(alice.clone(), &m, &id, &crate::settings::snapshot(), true);
            let job = f.invite.expect("the reader finds the invitation part");
            let read = load_invite(job);
            assert!(invite_loaded(read));
            let banner = current_banners().into_iter().find(|b| b.id == "invite").expect("the invitation banner");
            eprintln!("  banner: {} / {} / {}", banner.kicker, banner.detail, banner.extra);
            let acts: Vec<String> = banner.actions.iter().map(|a| a.id.clone()).collect();
            check(acts == ["apply"], &format!("counter: the banner offers Apply proposed changes ({acts:?})"));
            check(banner.extra.contains("Time: ") && banner.extra.contains("Also proposed, not applied: Title"), "counter: the time listed, the title named as not applied");
            check(!banner.extra.contains("Warning") && !banner.extra.contains("does not include verified"), "counter: bob's message is not flagged (Carol's earlier answer in it)");
            // the banner's own call (window::reading, ("invite", "apply"))
            let (ev, sender, mine) = invite_change_input().expect("the proposal as the banner holds it");
            let c = open_client().1.expect("the message's own login");
            let r = crate::invite::apply_proposal(&c, &ev, sender.as_deref(), &mine, &iana_time_zone::get_timezone().unwrap_or_default());
            check(r.is_ok(), &format!("counter: applied through the banner's call ({r:?})"));
            set_banner_step(&id, Banner::Invite, Step::Done("Proposed changes applied.".into()));
            check(current_banners().iter().find(|b| b.id == "invite").is_some_and(|b| b.actions.is_empty()), "counter: no button once applied");
            let back = crate::calendar::fetch_all(&alice).unwrap().events.into_iter().find(|e| e["uid"] == uid.as_str());
            check(back.as_ref().is_some_and(|e| e["start"] == "2030-07-02T14:00:00" && e["title"] == format!("Counter probe {tag}").as_str()),
                &format!("counter: alice's meeting now at 14:00, its title kept ({:?})", back.map(|e| (e["start"].clone(), e["title"].clone()))));
            detach();
        }
        // remove everything of the test: alice's meeting, its copies, the mails both ways
        std::thread::sleep(std::time::Duration::from_secs(3));
        for c in [&alice, &bob] {
            for e in crate::calendar::fetch_all(c).unwrap().events.into_iter().filter(|e| e["uid"] == uid.as_str()) { let _ = crate::cal_editor::destroy(c, e["id"].as_str().unwrap(), false); }
            let ids: Vec<Value> = find(c).iter().map(|m| m["id"].clone()).collect();
            if !ids.is_empty() { let _ = c.call(json!([["Email/set", {"accountId": c.account, "destroy": ids}, "d"]])); }
        }
        let left = [&alice, &bob].iter().map(|c| crate::calendar::fetch_all(c).unwrap().events.iter().filter(|e| e["uid"] == uid.as_str()).count() + find(c).len()).sum::<usize>();
        check(left == 0, &format!("clean: nothing of the test is left ({left})"));
        assert!(failures.is_empty(), "{failures:?}");
    }

    #[test]
    fn headers_unfold() {
        let h = vec![json!({"name": "List-Unsubscribe", "value": " <https://x.org/u?a=1>,\r\n\t<mailto:u@x.org>"}), json!({"name": "list-unsubscribe", "value": " second"})];
        assert_eq!(header(&h, "LIST-UNSUBSCRIBE").as_deref(), Some("<https://x.org/u?a=1>, <mailto:u@x.org>"));
        assert_eq!(headers_all(&h, "list-unsubscribe").len(), 2);
        assert_eq!(header(&h, "List-Id"), None);
    }

    #[test]
    fn unsubscribe_parsing() {
        let u = parse_unsubscribe("<https://news.example/unsub?u=4f2a9c>, <mailto:unsubscribe@news.example?subject=unsubscribe>", Some("List-Unsubscribe=One-Click")).unwrap();
        assert_eq!(u.http.as_deref(), Some("https://news.example/unsub?u=4f2a9c"));
        assert_eq!(u.mailto.as_deref(), Some("mailto:unsubscribe@news.example?subject=unsubscribe"));
        assert!(u.one_click && u.prefers_http());
        // one-click needs https and the exact token
        assert!(!parse_unsubscribe("<http://n.example/u>", Some("List-Unsubscribe=One-Click")).unwrap().one_click);
        assert!(!parse_unsubscribe("<https://n.example/u>", None).unwrap().one_click);
        let m = parse_unsubscribe("<mailto:leave@list.example?subject=Leave%20me+now&body=bye>", None).unwrap();
        assert!(!m.prefers_http());
        assert_eq!(unsubscribe_mailto(m.mailto.as_deref().unwrap()), Some(("leave@list.example".into(), Some("Leave me+now".into()), Some("bye".into()))));
        // refused: javascript links, no brackets, several or invalid recipients
        assert!(parse_unsubscribe("<javascript:alert(1)>", None).is_none());
        assert!(parse_unsubscribe("https://n.example/u", None).is_none());
        assert!(parse_unsubscribe("<mailto:a@x.org,b@x.org>", None).is_none());
        assert!(unsubscribe_mailto("mailto:not-an-address").is_none());
        // subject made one line and capped, body capped
        let (_, s, b) = unsubscribe_mailto(&format!("mailto:a@x.org?subject=a%0D%0Ab&body={}", "x".repeat(600))).unwrap();
        assert_eq!(s.as_deref(), Some("a b"));
        assert_eq!(b.unwrap().len(), 500);
        assert!(valid_email("a.b+c@sub.example.org"));
        assert!(!valid_email("a@b") && !valid_email("a b@c.org") && !valid_email("@c.org") && !valid_email("a@@c.org"));
    }

    /// A blob reaches another account as itself, by Blob/copy within one login, or downloaded
    /// and uploaded across logins (another login's unified-inbox row, Save to Files, Forward as
    /// attachment).
    #[test]
    fn a_blob_is_carried_the_way_its_accounts_allow() {
        assert_eq!(carry_plan(("s alice", "A"), ("s alice", "A")), Carry::Same);
        assert_eq!(carry_plan(("s alice", "G"), ("s alice", "A")), Carry::Copy);
        assert_eq!(carry_plan(("s bob", "B"), ("s alice", "A")), Carry::Transfer);
        assert_eq!(carry_plan(("s bob", "A"), ("s alice", "A")), Carry::Transfer, "the same account id on another login is not the same account");
        // the same account: nothing is asked of the server
        let c = Client::fake("https://carry.test", "A", &[], |_| panic!("no call for the same account"));
        assert_eq!(carry_blob(&c, &c, "A", &json!({"blobId": "B1", "name": "x.eml", "type": "message/rfc822"})).unwrap(), "B1");
        // a shared account of the same login: Blob/copy from it into the login's own
        let login = Client::fake("https://carry.test", "A", &[], |req| {
            assert_eq!(req[0][1], json!({"fromAccountId": "G", "accountId": "A", "blobIds": ["B2"]}));
            Ok(vec![json!(["Blob/copy", {"copied": {"B2": "B2a"}}, "b"])])
        });
        let shared = login.scoped("G");
        assert_eq!(carry_blob(&shared, &login, "A", &json!({"blobId": "B2"})).unwrap(), "B2a");
        assert!(carry_blob(&c, &c, "A", &json!({"name": "no blob"})).is_err());
    }

    #[test]
    fn basic_to_oauth_carries_the_blob_through_both_logins_even_for_the_same_principal() {
        let server = "https://carry-auth.example.test/work";
        let mut basic = Client::fake(server, "same", &[], |calls| {
            assert_eq!(calls[0][0], "blob/download");
            assert_eq!(calls[0][1], json!({"accountId":"same","blobId":"source-blob"}));
            Ok(vec![json!(["blob/download", {"text":"fixture bytes"}, "d"])])
        });
        let password = basic.login_descriptor(server, "").new();
        basic.bind_login(password, true);
        let mut oauth = Client::fake(server, "same", &[], |calls| {
            assert_eq!(calls[0][0], "blob/upload");
            assert_eq!(calls[0][1]["accountId"], "same");
            Ok(vec![json!(["blob/upload", {"blobId":"destination-blob","size":13}, "u"])])
        });
        let mut descriptor = oauth.login_descriptor(server, "").new();
        descriptor.kind = "oauth".into();
        oauth.bind_login(descriptor, true);
        assert_eq!(basic.username, oauth.username);
        assert_eq!(carry_blob(&basic, &oauth, "same", &json!({"blobId":"source-blob"})).unwrap(), "destination-blob");
    }

    #[test]
    fn blob_copy_between_accounts() {
        assert!(blob_copy_request("a1", "a1", "B").is_none());
        let r = blob_copy_request("shared9", "a1", "B").unwrap();
        assert_eq!(r[0][0], "Blob/copy");
        assert_eq!(r[0][1], json!({"fromAccountId": "shared9", "accountId": "a1", "blobIds": ["B"]}));
        assert_eq!(copied_blob(&json!([["Blob/copy", {"copied": {"B": "B2"}}, "b"]]), "B").unwrap(), "B2");
        assert!(copied_blob(&json!([["Blob/copy", {"copied": null, "notCopied": {"B": {"type": "blobNotFound"}}}, "b"]]), "B").is_err());
        assert!(copied_blob(&json!([["error", {"type": "accountNotFound"}, "b"]]), "B").is_err());
    }

    #[test]
    fn dkim_gate() {
        use crate::auth::{assess_list, Origin};
        let recv = "from mx.news.example by mx.mine.test (Stalwart) with ESMTPS id 1; Tue, 24 Nov 2026 10:00:00 +0000";
        let h = |ar: &str| vec![("received".to_string(), recv.to_string()), ("authentication-results".to_string(), ar.to_string())];
        let org = Origin { server_host: "mail.mine.test", imported: false, own_mail: false };
        let pass = assess_list(&h(" mx.mine.test; dkim=pass header.d=news.example; spf=pass"), &org);
        assert!(dkim_pass(&pass, "list@news.example"));
        assert!(!dkim_pass(&pass, "ceo@bank.example"), "a pass for another domain does not vouch for From");
        let fail = assess_list(&h(" mx.mine.test; dkim=fail header.d=news.example; spf=pass"), &org);
        assert!(!dkim_pass(&fail, "list@news.example"));
        assert!(!dkim_pass(&crate::auth::Trust::default(), "list@news.example"));
        // a results header the sender wrote (not the server's) never opens the one-click gate
        let forged = assess_list(&h(" mx.elsewhere.example; dkim=pass header.d=news.example"), &org);
        assert!(!dkim_pass(&forged, "list@news.example"));
        let sub = vec![("received".to_string(), recv.replace("ESMTPS", "ESMTPSA")), ("authentication-results".to_string(), " mx.mine.test; dkim=pass header.d=news.example".to_string())];
        assert!(!dkim_pass(&assess_list(&sub, &org), "list@news.example"), "submitted mail");
        assert!(one_click_post("http://insecure.example/u").is_err());
    }

    #[test]
    fn one_click_refuses_private_networks() {
        for u in ["https://127.0.0.1/u", "https://localhost/u", "https://10.1.2.3/u", "https://192.168.1.1/u", "https://[::1]/u", "https://169.254.169.254/latest"] {
            assert!(one_click_post(u).is_err(), "{u}");
        }
        assert!(public_ip("93.184.216.34".parse().unwrap()));
        assert!(!public_ip("100.64.0.1".parse().unwrap()));
        assert!(!public_ip("::ffff:127.0.0.1".parse().unwrap()));
        assert!(!public_ip("fd00::1".parse().unwrap()));
    }

    #[test]
    fn one_click_does_not_follow_redirects() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = s.read(&mut buf);
            s.write_all(b"HTTP/1.1 302 Found

Location: http://127.0.0.1:1/x

Content-Length: 0

Connection: close



").unwrap();
        });
        assert!(post_form(&format!("http://127.0.0.1:{port}/u"), None).unwrap_err().contains("redirected"));
        srv.join().unwrap();
    }

    #[test]
    fn one_click_posts_the_form_body() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            s.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            let mut buf = vec![0u8; 4096];
            let mut got = String::new();
            while !got.contains("One-Click") {
                let n = s.read(&mut buf).unwrap();
                if n == 0 { break; }
                got.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            got
        });
        post_form(&format!("http://127.0.0.1:{port}/unsub?u=1"), None).unwrap();
        let req = srv.join().unwrap();
        assert!(req.starts_with("POST /unsub?u=1 HTTP/1.1"));
        assert!(req.to_lowercase().contains("content-type: application/x-www-form-urlencoded"));
        assert!(req.ends_with("List-Unsubscribe=One-Click"));
        assert!(!req.to_lowercase().contains("cookie") && !req.to_lowercase().contains("authorization"));
    }

    #[test]
    fn names() {
        assert_eq!(strip_subject_prefixes("Re: Fwd: AW: hello"), "hello");
        assert_eq!(strip_subject_prefixes("RE[2]: x"), "x");
        assert_eq!(strip_subject_prefixes("Regarding: x"), "Regarding: x");
        assert_eq!(forward_subject("Re: Lunch"), "Fwd: Lunch");
        assert_eq!(forward_subject(""), "");
        assert_eq!(sanitize_part("a/b:c??  d.", 80), "a_b_c_ d");
        assert_eq!(bundle_name("Q3 report: final"), "attachments_Q3 report_ final.zip");
        assert_eq!(bundle_name("  "), "attachments.zip");
        let m = json!({"subject": "Invoice 12/2026", "receivedAt": "2026-11-16T09:05:07Z"});
        let n = eml_export_name(&m);
        assert!(n.ends_with("-Invoice 12_2026.eml") && n.starts_with("2026-11-16 "), "{n}");
    }

    #[test]
    fn long_message_notice_offers_the_load_only_below_the_refetch_limit() {
        // cut at the open limit (the refetch failed, or none was tried): the action is there
        let m = json!({"__bodyLimit": 2_000_000});
        let (d, can) = trunc_notice(&m, &Step::Idle);
        assert!(can && d.contains("first 2 MB"), "{d}");
        assert!(trunc_notice(&json!({}), &Step::Idle).1, "no limit noted: the open limit applies");
        let (d, can) = trunc_notice(&m, &Step::Failed("Offline".into()));
        assert!(can && d == "Could not load it: Offline");
        // still cut at 8 MB: a second refetch would get the same, so the notice points at the source
        let (d, can) = trunc_notice(&json!({"__bodyLimit": 8_000_000}), &Step::Idle);
        assert!(!can && d.contains("8 MB") && d.contains("View source"), "{d}");
    }

    #[test]
    fn truncation_and_source_cut() {
        let m = json!({"htmlBody": [{"partId": "2"}], "textBody": [{"partId": "1"}], "bodyValues": {"1": {"value": "a", "isTruncated": false}, "2": {"value": "b", "isTruncated": true}}});
        assert!(displayed_truncated(&m));
        let ok = json!({"textBody": [{"partId": "1"}], "bodyValues": {"1": {"value": "a", "isTruncated": false}}, "attachments": [{"partId": "9"}]});
        assert!(!displayed_truncated(&ok));
        let small = "abc";
        assert_eq!(source_shown(small), ("abc", false));
        let big = format!("{}é", "x".repeat(SOURCE_DISPLAY_LIMIT - 1));
        let (s, cut) = source_shown(&big);
        assert!(cut && s.len() == SOURCE_DISPLAY_LIMIT - 1);
    }

    #[test]
    fn files_tree_and_nodes() {
        let nodes = vec![
            json!({"id": "a", "name": "Work", "nodeType": "directory", "parentId": null}),
            json!({"id": "b", "name": "2026", "nodeType": "directory", "parentId": "a"}),
            json!({"id": "t", "name": ".Trash", "nodeType": "directory", "parentId": null}),
            json!({"id": "t1", "name": "old", "nodeType": "directory", "parentId": "t"}),
            json!({"id": "f", "name": "x.pdf", "nodeType": "file", "parentId": "a", "blobId": "B"}),
            json!({"id": "c", "@type": "Directory", "name": "archive", "parentId": null}),
        ];
        assert_eq!(folder_tree(&nodes), vec![("c".into(), "archive".into(), 0), ("a".into(), "Work".into(), 0), ("b".into(), "2026".into(), 1)]);
        assert_eq!(file_node(true, Some("a"), "x.pdf", "B", "application/pdf"), json!({"@type": "File", "parentId": "a", "name": "x.pdf", "blobId": "B", "mediaType": "application/pdf"}));
        assert_eq!(file_node(false, None, "x", "B", "t"), json!({"parentId": null, "name": "x", "blobId": "B", "type": "t"}));
    }

    #[test]
    fn message_attachments() {
        assert!(is_message_attachment(&json!({"type": "message/rfc822"})));
        assert!(is_message_attachment(&json!({"type": "application/octet-stream", "name": "Fwd.EML"})));
        assert!(!is_message_attachment(&json!({"type": "application/pdf", "name": "a.pdf"})));
    }

    #[test]
    fn unsub_prefers_mail_over_unvouched_one_click_and_banner_matches() {
        let client = Client::fake("https://mail.mine.test", "a", &[], |_| Ok(vec![]));
        let recv = "from mx.news.example by mx.mine.test (Stalwart) with ESMTPS id 1; Tue, 24 Nov 2026 10:00:00 +0000";
        let make_msg = |unsub: &str, post: Option<&str>, ar: Option<&str>| {
            let mut headers = vec![
                json!({"name": "Received", "value": recv}),
                json!({"name": "List-Unsubscribe", "value": unsub}),
            ];
            if let Some(p) = post { headers.push(json!({"name": "List-Unsubscribe-Post", "value": p})); }
            if let Some(a) = ar { headers.push(json!({"name": "Authentication-Results", "value": a})); }
            json!({"id": "u1", "from": [{"email": "list@news.example"}], "headers": headers})
        };
        let both = "<https://news.example/unsub?u=1>, <mailto:leave@news.example?subject=Bye&body=Please%20remove>";

        // 1. Aligned DKIM pass + one-click: stays POST and banner says one-click without opening a page
        let m_post = make_msg(both, Some("List-Unsubscribe=One-Click"), Some(" mx.mine.test; dkim=pass header.d=news.example"));
        let u_post = parse_unsubscribe(both, Some("List-Unsubscribe=One-Click")).unwrap();
        let how = unsub_how_for(&u_post, "u1", &m_post, Some(&client));
        assert_eq!(how, UnsubHow::Post("https://news.example/unsub?u=1".into()));
        let b = unsub_banner(&how, &Step::Confirm);
        assert!(b.detail.contains("without opening a page"), "{}", b.detail);

        // 2. One-click without aligned DKIM pass + valid mailto: uses mail with its confirmation
        let m_unvouched = make_msg(both, Some("List-Unsubscribe=One-Click"), Some(" mx.mine.test; dkim=fail header.d=news.example"));
        let how = unsub_how_for(&u_post, "u1", &m_unvouched, Some(&client));
        assert_eq!(how, UnsubHow::Mail { to: "leave@news.example".into(), subject: Some("Bye".into()), body: Some("Please remove".into()) });
        let b = unsub_banner(&how, &Step::Confirm);
        assert!(b.detail.contains("To: leave@news.example") && b.detail.contains("Subject: Bye"), "{}", b.detail);
        assert_eq!(b.extra, "Please remove");
        assert!(!b.detail.contains("without opening a page"));

        // 3. One-click without aligned DKIM pass and no valid mailto: browser, banner says browser (not one-click)
        for hdr in ["<https://news.example/unsub?u=1>", "<https://news.example/unsub?u=1>, <mailto:a@news.example,b@news.example>"] {
            let u = parse_unsubscribe(hdr, Some("List-Unsubscribe=One-Click")).unwrap();
            let how = unsub_how_for(&u, "u1", &m_unvouched, Some(&client));
            assert_eq!(how, UnsubHow::Browser("https://news.example/unsub?u=1".into()));
            let b = unsub_banner(&how, &Step::Confirm);
            assert!(b.detail.contains("opens in your browser"), "{}", b.detail);
            assert!(!b.detail.contains("without opening a page"));
        }

        // 4. Plain https page (no List-Unsubscribe-Post, or unknown token) + mailto: keeps browser
        for post in [None, Some("unknown")] {
            let u = parse_unsubscribe(both, post).unwrap();
            let m = make_msg(both, post, None);
            let how = unsub_how_for(&u, "u1", &m, Some(&client));
            assert_eq!(how, UnsubHow::Browser("https://news.example/unsub?u=1".into()));
            let b = unsub_banner(&how, &Step::Confirm);
            assert!(b.detail.contains("opens in your browser"), "{}", b.detail);
        }
    }
}

#[cfg(test)]
#[test]
fn clean_full_refetch_reopens_the_links_without_dropping_other_keywords() {
    use serde_json::json;
    let prior = json!({"id":"long","keywords":{"$phishing":true,"$seen":true},"__bodyLinksOff":true,
        "htmlBody":[{"partId":"1","type":"text/html"}],"bodyValues":{"1":{"value":"cut","isTruncated":true}}});
    let client = Client::fake("https://reader-clean.example.test", "a", &[], |calls| {
        Ok(vec![json!(["Email/get",{"accountId":"a","list":[{"id":"long","keywords":{"$flagged":true},
            "bodyValues":{"1":{"value":"<a href=\"https://example.test\">Full body</a>"}}}]},calls[0][2]])])
    });
    let (fresh, prepared) = fetch_full_body(&client, "long", &prior).unwrap();
    assert_eq!(fresh["keywords"], json!({"$seen":true,"$flagged":true}));
    assert!(!full_body_current(prepared, &fresh, false, false).links_off);
    let mut cache = crate::bodycache::BodyCache::default();
    cache.put("a", "long", prior);
    cache.set_bodies("a", "long", &fresh);
    let reopened = cache.get("a", "long").unwrap();
    assert!(!full_body_current(crate::prepare_message_body(&reopened), &reopened, false, false).links_off);
}

/// Use the direct parent. An older References ancestor is not the answered message.
pub(crate) fn sent_reply(rows: &[Value], sent: &str, original: &str) -> Option<(String, chrono::DateTime<chrono::Local>)> {
    rows.iter().filter_map(|row| {
        if row["mailboxIds"][sent] != true || row["keywords"]["$draft"] == true { return None; }
        let direct = row["inReplyTo"].as_array().filter(|ids| !ids.is_empty());
        let matches = match direct {
            Some(ids) => ids.iter().any(|id| id.as_str() == Some(original)),
            None => row["references"].as_array()?.last()?.as_str()? == original,
        };
        if !matches { return None; }
        let date = chrono::DateTime::parse_from_rfc3339(row["sentAt"].as_str()?).ok()?;
        Some((row["id"].as_str()?.to_owned(), date.with_timezone(&chrono::Local)))
    }).max_by_key(|(_, date)| *date)
}

#[test]
fn reply_banner_needs_a_sent_direct_reply_with_a_date() {
    let sent = json!({"id":"one","mailboxIds":{"s":true},"sentAt":"2026-12-12T14:05:00Z","inReplyTo":["original"]});
    let mut via_ref = sent.clone();
    via_ref["id"] = json!("two");
    via_ref["inReplyTo"] = Value::Null;
    via_ref["references"] = json!(["ancestor", "original"]);
    assert!(sent_reply(&[sent.clone()], "s", "original").is_some());
    assert!(sent_reply(&[via_ref.clone()], "s", "original").is_some());
    assert!(sent_reply(&[via_ref], "s", "ancestor").is_none());
    for (field, value) in [("mailboxIds", json!({"inbox":true})), ("sentAt", Value::Null),
        ("keywords", json!({"$draft":true})), ("inReplyTo", json!(["original-long"]))] {
        let mut other = sent.clone();
        other[field] = value;
        assert!(sent_reply(&[other], "s", "original").is_none());
    }
}
