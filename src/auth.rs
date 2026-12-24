//! The receiving server's Authentication-Results (RFC 8601), read the way Bulwark's
//! lib/email-headers.ts does: only a pass that aligns with the From domain (DMARC relaxed
//! alignment, no public-suffix list) says anything about the visible sender.
use serde_json::{json, Value};

/// One result of an Authentication-Results header: method, result and its properties.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthResult {
    pub method: String,
    pub result: String,
    pub props: Vec<(String, String)>,
}

impl AuthResult {
    pub fn prop(&self, k: &str) -> Option<&str> {
        self.props.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.as_str())
    }
}

/// Split one Authentication-Results value into its `;`-separated parts (RFC 8601 §2.2),
/// dropping comments. A `;` or a parenthesis inside a quoted string (the envelope local part
/// in `smtp.mailfrom="a;dmarc=pass"@x.net` is sender-chosen text, also in a header the
/// server wrote) does not split or open a comment, and a quote inside a comment does not
/// open a string. The text is bounded: an absurd header is not read.
fn split_parts(header: &str) -> Vec<String> {
    let mut parts = vec![];
    let mut cur = String::new();
    let (mut depth, mut quoted) = (0usize, false);
    let mut chars = header.chars().take(MAX_HEADER);
    while let Some(c) = chars.next() {
        if c == '\\' && (quoted || depth > 0) {
            let next = chars.next();
            if depth == 0 { cur.push(c); if let Some(n) = next { cur.push(n); } }
            continue;
        }
        if quoted { cur.push(c); if c == '"' { quoted = false; } continue; }
        if depth > 0 {
            match c { '(' => depth += 1, ')' => depth -= 1, _ => {} }
            if depth == 0 { cur.push(' '); }
            continue;
        }
        match c {
            '(' => depth = 1,
            '"' => { quoted = true; cur.push(c); }
            ';' => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    parts.into_iter().map(|p| p.trim().to_string()).collect()
}

/// Longest Authentication-Results (or Received) value looked at.
const MAX_HEADER: usize = 16 * 1024;

/// Whitespace-separated tokens, a quoted string (with its spaces) staying one token.
fn tokens(part: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let (mut quoted, mut escaped) = (false, false);
    for c in part.chars() {
        if escaped { cur.push(c); escaped = false; continue; }
        if quoted && c == '\\' { escaped = true; continue; }
        if c == '"' { quoted = !quoted; cur.push(c); continue; }
        if c.is_whitespace() && !quoted { if !cur.is_empty() { out.push(std::mem::take(&mut cur)); } continue; }
        cur.push(c);
    }
    if !cur.is_empty() { out.push(cur); }
    out
}

fn unquote(v: &str) -> String {
    v.strip_prefix('"').map(|r| r.strip_suffix('"').unwrap_or(r)).unwrap_or(v).to_string()
}

/// One resinfo: the method must open the part (`dmarc=pass`), so a `dmarc=pass` that sits
/// inside a property value is never taken for a result. The first value of a property wins.
fn parse_resinfo(part: &str) -> Option<AuthResult> {
    let toks = tokens(part);
    let (m, r) = toks.first()?.split_once('=')?;
    let method = m.split('/').next().unwrap_or("").to_ascii_lowercase();
    let ok = !method.is_empty() && method.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !r.is_empty() && r.chars().all(|c| c.is_ascii_alphabetic());
    if !ok { return None; }
    let mut props: Vec<(String, String)> = vec![];
    for t in &toks[1..] {
        if let Some((k, v)) = t.split_once('=') {
            let k = k.to_ascii_lowercase();
            if !k.is_empty() && !props.iter().any(|(n, _)| *n == k) { props.push((k, unquote(v))); }
        }
    }
    Some(AuthResult { method, result: r.to_ascii_lowercase(), props })
}

/// Parse one Authentication-Results value (its authserv-id, the first part, is skipped).
pub fn parse(ar: &str) -> Vec<AuthResult> {
    split_parts(ar).iter().skip(1).filter_map(|p| parse_resinfo(p)).collect()
}

/// The authserv-id of an Authentication-Results value (lower case, no trailing dot, no version).
pub fn authserv_id(ar: &str) -> String {
    let first = split_parts(ar).into_iter().next().unwrap_or_default();
    unquote(tokens(&first).first().map(String::as_str).unwrap_or("")).trim_end_matches('.').to_ascii_lowercase()
}

/// The domain part of an address, lower-case, without a trailing dot; None if it has no dot.
pub fn domain_of(addr: &str) -> Option<String> {
    let d = addr.rsplit('@').next()?.trim().trim_end_matches('>').trim_end_matches('.').to_ascii_lowercase();
    (d.contains('.') && !d.starts_with('.') && !d.contains(char::is_whitespace) && !d.contains(['<', '>', '@'])).then_some(d)
}

/// Keep the parent/child check and never cross a registration boundary.
pub fn aligned(from_domain: &str, candidate: Option<&str>) -> bool {
    let Some(o) = candidate.and_then(|c| domain_of(&format!("@{c}"))) else { return false };
    o == from_domain || ((o.ends_with(&format!(".{from_domain}")) || from_domain.ends_with(&format!(".{o}")))
        && psl::domain_str(from_domain).is_some_and(|root| psl::domain_str(&o) == Some(root)))
}

/// A DKIM pass whose signing domain (header.d) aligns with `from_domain`.
pub fn aligned_dkim_pass(res: &[AuthResult], from_domain: &str) -> bool {
    res.iter().any(|r| r.method == "dkim" && r.result == "pass" && aligned(from_domain, r.prop("header.d")))
}

/// Whether the checks tie the message to its From address: dmarc=pass, or an aligned SPF
/// (MAIL FROM, never HELO) or DKIM pass.
pub fn aligned_pass(res: &[AuthResult], from: &str) -> bool {
    let Some(d) = domain_of(from) else { return false };
    res.iter().any(|r| r.method == "dmarc" && r.result == "pass")
        || res.iter().any(|r| r.method == "spf" && r.result == "pass" && r.prop("smtp.mailfrom").is_some_and(|m| aligned(&d, Some(&domain_of(m).unwrap_or_default()))))
        || aligned_dkim_pass(res, &d)
}

/// A failure that leaves the From domain unauthenticated (a DMARC fail always counts; a single
/// mechanism failing does not when an aligned pass vouches for the sender).
pub fn failure(res: &[AuthResult], verified: bool) -> bool {
    if res.iter().any(|r| r.method == "dmarc" && r.result == "fail") { return true; }
    if verified { return false; }
    res.iter().any(|r| (r.method == "dkim" && matches!(r.result.as_str(), "fail" | "policy" | "permerror"))
        || (r.method == "spf" && matches!(r.result.as_str(), "fail" | "softfail" | "permerror")))
}


// ---------------------------------------------------------------- trust (R3-06)

/// The one place an Authentication-Results header is believed. Everything that reads mail
/// authentication (the verified-brand badge, the sender logo, the invitation assessment, the
/// one-click unsubscribe gate) goes through [`assess`] and takes only [`Trust::results`].
///
/// The rule (RFC 8601 §5, §7.1; Bulwark `authenticationResultsOnReceipt`, C# R3-06): the
/// results are the server's own only when they stand in the block our server wrote when the
/// message arrived, which is
///   1. the first results header below the topmost `Received` header (a receiving server writes
///      its Received line first and its results right under it; trace headers may sit between,
///      a second Received may not; later results headers add SPF failures only),
///   2. that Received names our server (`by <host>`) and records no authenticated submission
///      (`with ESMTPSA`, `ESMTPA`, `LMTPA`: the client handed the message in, so the text
///      below is the client's own), and
///   3. the header carries our server's authserv-id.
/// Any Authentication-Results above the topmost Received, a message with no Received, a
/// message imported from a file or one the user wrote (Sent, Drafts) earns nothing.
///
/// Limit: Stalwart keeps a signed-in user's own headers when a mail is submitted over JMAP and
/// adds nothing above them, so a forged Received line followed by a forged results line can
/// still look like the server's. No client-side check closes that (every marker in a header
/// is text the sender can write); it needs the server. Only a user of the same server can do
/// it, and what it can buy is a badge on mail from that server.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Trust {
    /// The message carries an Authentication-Results header (trusted or not).
    pub present: bool,
    /// The results are the server's own.
    pub trusted: bool,
    /// The server's results; empty unless `trusted`.
    pub results: Vec<AuthResult>,
}

/// What is known about where a message came from.
#[derive(Debug, Clone, Copy)]
pub struct Origin<'a> {
    /// The host of the account's JMAP URL (the server's name).
    pub server_host: &'a str,
    /// Came in from a file (`$imported`): the server never checked it.
    pub imported: bool,
    /// The user's own mail (a folder Sent or Drafts, or `$draft`): no verdict.
    pub own_mail: bool,
}

impl<'a> Origin<'a> {
    /// The origin of a message `m` (Email/get) on the server `server_host`, in folders of `roles`.
    pub fn of(m: &Value, server_host: &'a str, roles: &[String]) -> Origin<'a> {
        Origin {
            server_host,
            imported: m["keywords"]["$imported"].as_bool() == Some(true),
            own_mail: is_own_mail(roles, m["keywords"]["$draft"].as_bool() == Some(true)),
        }
    }
}

/// Whether the keyword and folder facts say the user wrote the message.
pub fn is_own_mail(roles: &[String], draft: bool) -> bool {
    draft || roles.iter().any(|r| matches!(r.as_str(), "sent" | "drafts"))
}

/// A JMAP `headers` list as (lower-case name, unfolded value) in message order.
pub fn header_list(headers: &[Value]) -> Vec<(String, String)> {
    headers.iter().filter_map(|h| {
        let name = h["name"].as_str()?.to_ascii_lowercase();
        let value = crate::reader::unfold(h["value"].as_str()?);
        Some((name, value))
    }).collect()
}

/// [`assess_list`] for the `headers` of an Email/get.
pub fn assess(headers: &[Value], origin: &Origin) -> Trust {
    assess_list(&header_list(headers), origin)
}

/// The judgement, on headers in message order.
pub fn assess_list(headers: &[(String, String)], origin: &Origin) -> Trust {
    assess_results(headers, origin, true)
}

fn assess_results(headers: &[(String, String)], origin: &Origin, include_earlier_spf: bool) -> Trust {
    let is_ar = |h: &(String, String)| h.0 == "authentication-results";
    let present = headers.iter().any(is_ar);
    let untrusted = Trust { present, trusted: false, results: vec![] };
    if !present || origin.imported || origin.own_mail || origin.server_host.trim().is_empty() { return untrusted; }
    let Some(r) = headers.iter().position(|h| h.0 == "received") else { return untrusted };
    // anything above our server's own Received was not written by it
    if headers[..r].iter().any(is_ar) { return untrusted; }
    if is_submission(&headers[r].1) || !received_by(&headers[r].1, origin.server_host) { return untrusted; }
    // The server's results are the FIRST results header below that Received (Bulwark
    // `own = perHeader[0]`): a header the sender planted after it is never believed for a pass.
    // Other trace headers (Received-SPF, ARC-*, X-...) may sit in between, a second Received may not.
    let Some(first) = headers[r + 1..].iter()
        .take_while(|h| h.0 != "received" && (include_earlier_spf || h.0 != "return-path"))
        .position(is_ar).map(|i| r + 1 + i) else { return untrusted };
    if !same_server(&authserv_id(&headers[first].1), origin.server_host) { return untrusted; }
    let mut results = parse(&headers[first].1);
    // later results headers (an earlier hop's, or planted) add SPF failures only (Bulwark
    // email-headers.ts): DKIM and DMARC come from our own header, so a forwarder's or a list's
    // dkim=fail / dmarc=none does not sink genuine mail, and nothing later can add a pass
    if include_earlier_spf {
        for h in headers[first + 1..].iter().filter(|h| is_ar(h)) {
            results.extend(parse(&h.1).into_iter().filter(|x| x.method == "spf" && matches!(x.result.as_str(), "fail" | "softfail" | "permerror")));
        }
    }
    if results.is_empty() { return untrusted; }
    Trust { present, trusted: true, results }
}

/// Show details lists the receiving server's authentication results. Sender warnings also
/// consider earlier SPF failures.
pub fn detail_checks<'a>(headers: &'a [Value], origin: &Origin) -> (Trust, &'a [Value]) {
    (assess_results(&header_list(headers), origin, false), server_block(headers, origin))
}

fn named(header: &Value, name: &str) -> bool {
    header["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))
}

/// Stalwart's delivery status and SMTP checks. The ordered checks after our receiving hop
/// require our Authentication-Results and the boundary before the original message's fields.
/// Without an inbound hop, only the local delivery prefix ending in a bare `No` counts.
pub fn server_block<'a>(headers: &'a [Value], origin: &Origin) -> &'a [Value] {
    if origin.imported || origin.own_mail || origin.server_host.trim().is_empty() { return &[]; }
    let Some(r) = headers.iter().position(|h| named(h, "Received")) else {
        let start = usize::from(headers.first().is_some_and(|h| named(h, "Return-Path")));
        return match headers.get(start..start + 2) {
            Some([delivered, status]) if named(delivered, "Delivered-To") && named(status, "X-Spam-Status")
                && status["value"].as_str().is_some_and(|s| s.trim().eq_ignore_ascii_case("no")) => &headers[..start + 2],
            _ => &[],
        };
    };
    let received = crate::reader::unfold(headers[r]["value"].as_str().unwrap_or(""));
    if is_submission(&received) || !received_by(&received, origin.server_host) { return &[]; }
    let trace_prefix = headers[..r].iter().all(|h| {
        matches!(h["name"].as_str().unwrap_or("").to_ascii_lowercase().as_str(),
            "x-original-to" | "delivered-to" | "return-path" | "received-spf" | "authentication-results"
            | "x-spam-status" | "x-spam-score" | "x-spam-level" | "x-spam-flag"
            | "x-spam-result" | "x-spamd-result" | "x-rspamd-score" | "x-rspamd-action"
            | "x-spam-action" | "x-spam-ai" | "x-spam-llm")
    });
    if !trace_prefix { return &[]; }
    let prefix = &headers[..=r];
    let has_delivery_verdict = prefix.iter().find(|h| named(h, "X-Spam-Status")).and_then(|h| h["value"].as_str())
        .and_then(|value| value.trim_start().split(|c: char| c.is_ascii_whitespace() || c == ',' || c == ';').next())
        .is_some_and(|word| word.eq_ignore_ascii_case("yes") || word.eq_ignore_ascii_case("no"));
    if !has_delivery_verdict { return prefix; }
    let suffix = &headers[r + 1..];
    &headers[..prefix.len() + stalwart_smtp_checks(suffix, origin.server_host)]
}

/// The SMTP fields Stalwart writes after its hop end at Return-Path or the next Received.
/// An incomplete or unexpected sequence leaves the prefix verdict available on its own.
fn stalwart_smtp_checks(headers: &[Value], host: &str) -> usize {
    let [results, rest @ ..] = headers else { return 0 };
    if !named(results, "Authentication-Results")
        || !results["value"].as_str().is_some_and(|value| same_server(&authserv_id(value), host)) { return 0; }
    let Some(end) = rest.iter().position(|h| named(h, "Return-Path") || named(h, "Received")) else { return 0 };
    let mut ordered = ["Received-SPF", "X-Spam-Result", "X-Spam-LLM", "X-Spam-AI", "X-Spam-Score"].into_iter();
    if rest[..end].iter().all(|h| ordered.by_ref().any(|name| named(h, name))) { end + 1 } else { 0 }
}

/// `with` protocols (RFC 3848) that record an authenticated submission or local hand-over.
pub fn is_submission(received: &str) -> bool {
    let clean = split_parts(received).join(" ").to_ascii_lowercase();
    let toks: Vec<&str> = clean.split_whitespace().collect();
    toks.windows(2).any(|w| {
        w[0] == "with" && {
            let p = w[1].trim_end_matches([';', ',']);
            let p = p.strip_prefix("utf8").unwrap_or(p);
            matches!(p, "esmtpa" | "esmtpsa" | "smtpa" | "smtpsa" | "lmtpa" | "lmtpsa")
        }
    })
}

/// The first `by <host>` outside comments in a Received header.
pub(crate) fn receiving_host(received: &str) -> Option<String> {
    // comments hold sender-chosen text (the "from" part's rDNS note); the by-clause is ours
    let mut text = String::new();
    let mut depth = 0usize;
    for c in received.chars().take(MAX_HEADER) {
        match c { '(' => depth += 1, ')' if depth > 0 => depth -= 1, _ if depth == 0 => text.push(c), _ => {} }
    }
    let mut tokens = text.split_whitespace();
    tokens.find(|word| word.eq_ignore_ascii_case("by"))?;
    tokens.next().map(|host| host.trim_end_matches(';').to_string())
}

/// Whether the first `by <host>` of a Received header is our server.
fn received_by(received: &str, server_host: &str) -> bool {
    receiving_host(received).is_some_and(|host| same_server(&host, server_host))
}

/// Whether a host name (an authserv-id or a Received `by`) is the account's server: the JMAP
/// host itself, or a name under the same registered domain (a mail host `mx.example.org`
/// behind `jmap.example.org`).
pub fn same_server(id: &str, server_host: &str) -> bool {
    let id = id.trim().trim_end_matches('.').to_ascii_lowercase();
    let host = server_host.trim().trim_end_matches('.').to_ascii_lowercase();
    if id.is_empty() || host.is_empty() { return false; }
    id == host || (id.contains('.') && host.contains('.') && crate::avatars::valid_domain(&id)
        && crate::avatars::valid_domain(&host) && host.parse::<std::net::IpAddr>().is_err()
        && psl::domain_str(&id).is_some_and(|root| psl::domain_str(&host) == Some(root)))
}

/// The worst DMARC result there is (fail, then permerror and temperror, then none, then pass).
pub fn dmarc(res: &[AuthResult]) -> Option<&AuthResult> {
    let rank = |r: &str| match r { "fail" => 3, "pass" => 0, "none" => 1, _ => 2 };
    res.iter().filter(|r| r.method == "dmarc").max_by_key(|r| rank(&r.result))
}

/// Whether the results say the message passed DMARC for exactly `from_domain` (the domain of
/// the From address): the worst DMARC result is a pass for that header.from, and nothing else
/// in the results says the message is spoofed (Bulwark brandIndicatorDomain). Stricter than
/// Bulwark in one point: the result must name its header.from.
pub fn dmarc_pass_for(res: &[AuthResult], from_domain: &str) -> bool {
    let Some(d) = dmarc(res) else { return false };
    let checked = d.prop("header.from").and_then(|h| domain_of(&format!("@{h}")));
    let hard_spf_fail = res.iter().any(|r| r.method == "spf" && r.result == "fail")
        && !res.iter().any(|r| r.method == "dkim" && r.result == "pass");
    d.result == "pass" && checked.as_deref() == Some(from_domain) && !hard_spf_fail
}

/// The From domain of a message whose results are trusted and passed DMARC for it, for the
/// sender logo and the verified-brand badge.
pub fn brand_domain(m: &Value, origin: &Origin) -> Option<String> {
    sender_auth(m, origin).brand
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SenderAuth {
    pub brand: Option<String>,
    pub failed_dmarc: bool,
}

pub fn sender_auth(m: &Value, origin: &Origin) -> SenderAuth {
    if origin.imported || origin.own_mail || origin.server_host.is_empty() { return SenderAuth::default(); }
    let from = m["from"][0]["email"].as_str().unwrap_or("");
    let Some(domain) = domain_of(from) else { return SenderAuth::default() };
    let Some(headers) = m["headers"].as_array() else { return SenderAuth::default() };
    // Only these two header types matter to the trust decision, in their original order.
    let mut trace = Vec::new();
    for h in headers {
        let name = h["name"].as_str().unwrap_or("");
        if !name.eq_ignore_ascii_case("Received") && !name.eq_ignore_ascii_case("Authentication-Results") { continue; }
        let Some(value) = h["value"].as_str() else { return SenderAuth::default() };
        if trace.len() >= 64 || value.len() > MAX_HEADER { return SenderAuth::default(); }
        trace.push((name.to_ascii_lowercase(), crate::reader::unfold(value)));
    }
    let t = assess_list(&trace, origin);
    let failed_dmarc = t.trusted && crate::trust::forged(&t, from) && t.results.iter().any(|r| {
        r.method == "dmarc" && r.result == "fail"
            && r.prop("header.from").and_then(|d| domain_of(&format!("@{d}"))).as_deref() == Some(domain.as_str())
    });
    SenderAuth { brand: (t.trusted && dmarc_pass_for(&t.results, &domain)).then_some(domain), failed_dmarc }
}

/// A cheap hint from the lightweight list property. It never vouches for a sender:
/// the reader's trusted ordered trace is required before using either verdict.
pub fn needs_sender_trace(m: &Value) -> (bool, bool) {
    let mut pass = false;
    let mut fail = false;
    for h in m["header:Authentication-Results:all"].as_array().into_iter().flatten().take(64) {
        let Some(text) = h.as_str().filter(|s| s.len() <= MAX_HEADER) else { continue };
        for result in parse(text).into_iter().filter(|r| r.method == "dmarc") {
            pass |= result.result == "pass";
            fail |= result.result == "fail";
        }
    }
    (pass, fail)
}

/// The reader's sender check (Bulwark 1.22.2 `getSenderVerification`, message-details.tsx
/// `senderCheckText`): whether our server's checks back the visible From domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus { Failed, Unverified }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenderCheck {
    pub status: CheckStatus,
    /// The From domain.
    pub domain: String,
    /// The domain that actually sent it (a passing DKIM signer, else the envelope), when it differs.
    pub sent_from: Option<String>,
}

impl SenderCheck {
    /// Bulwark's label (`email_viewer.sender_check.*_label`).
    pub fn label(&self) -> &'static str {
        match self.status { CheckStatus::Failed => "Sender check failed", CheckStatus::Unverified => "Unverified sender" }
    }
    /// Bulwark's sentence (`email_viewer.sender_check.*`).
    pub fn message(&self) -> String {
        let d = &self.domain;
        match (self.status, &self.sent_from) {
            (CheckStatus::Failed, Some(h)) => format!("This message claims to be from {d}, but it was sent from {h} and failed {d}'s sender checks. It may be forged."),
            (CheckStatus::Failed, None) => format!("This message claims to be from {d}, but it failed that domain's sender checks. It may be forged."),
            (CheckStatus::Unverified, Some(h)) => format!("This message claims to be from {d}, but it was sent from {h} and has no valid signature from {d}."),
            (CheckStatus::Unverified, None) => format!("This message claims to be from {d}, but nothing confirms that. It has no valid signature from {d} and didn't come from a server {d} authorizes."),
        }
    }
}

/// Bulwark `email_viewer.sender_check.caution`.
pub const CHECK_CAUTION: &str = "Be careful with links, attachments and requests for passwords or payment details.";

/// The original domain of an SRS-rewritten envelope address (Bulwark `srsOriginalDomain`).
fn srs_original_domain(addr: &str) -> Option<String> {
    let at = addr.rfind('@')?;
    let fields: Vec<&str> = addr[..at].split('=').collect();
    let tag = fields[0].to_ascii_uppercase();
    let i = if tag == "SRS0" { 3 } else if tag == "SRS1" && fields.get(3) == Some(&"") { 6 } else { return None };
    if fields.len() <= i + 1 { return None; }
    domain_of(&format!("@{}", fields[i]))
}

/// The sender check of a message whose results are `t` and whose From is `from`. None when the
/// checks back the From, when there are no results of our server's to judge by (imported, own
/// mail, results the sender wrote: Bulwark reads only the server's own), or no From domain.
pub fn sender_check(t: &Trust, from: &str) -> Option<SenderCheck> {
    if !t.trusted { return None; }
    let res = &t.results;
    if !res.iter().any(|r| matches!(r.method.as_str(), "spf" | "dkim" | "dmarc")) { return None; }
    let domain = domain_of(from)?;
    let dkim = res.iter().find(|r| r.method == "dkim" && r.result == "pass")
        .and_then(|r| r.prop("header.d")).and_then(|d| domain_of(&format!("@{d}")));
    // Stalwart writes the HELO result before the MAIL FROM one: take the first with a mailfrom
    let envelope = res.iter().filter(|r| r.method == "spf").find_map(|r| r.prop("smtp.mailfrom"));
    let sender = dkim.or_else(|| envelope.and_then(|e| {
        srs_original_domain(e).or_else(|| domain_of(&if e.contains('@') { e.to_string() } else { format!("@{e}") }))
    }));
    let sent_from = sender.filter(|s| *s != domain);
    let aligned = aligned_pass(res, from);
    let status = if spoofed(res) { CheckStatus::Failed } else if aligned { return None } else { CheckStatus::Unverified };
    Some(SenderCheck { status, domain, sent_from })
}

/// Bulwark `isAuthenticationSpoofed`: DMARC failed, or SPF failed with no DKIM pass at all.
/// (Separate from [`failure`], which `trust::forged` uses.)
fn spoofed(res: &[AuthResult]) -> bool {
    let has = |m: &str, v: &str| res.iter().any(|r| r.method == m && r.result.eq_ignore_ascii_case(v));
    has("dmarc", "fail") || (has("spf", "fail") && !has("dkim", "pass"))
}

/// Bulwark's result words (`email_viewer.authentication.result.*`).
pub fn result_word(r: &str) -> String {
    match r.to_ascii_lowercase().as_str() {
        "pass" => "Pass".into(), "fail" => "Fail".into(), "softfail" => "Soft fail".into(), "neutral" => "Neutral".into(), "mismatch" => "Mismatch".into(),
        "permerror" => "Permanent error".into(), "temperror" => "Temporary error".into(), "none" => "None".into(), _ => r.to_string(),
    }
}

/// The SPF, DKIM and DMARC lines of the details panel, one per result of our server's
/// (Bulwark message-details.tsx AuthChip: name, result word, then the domain checked).
pub fn check_lines(t: &Trust) -> Vec<String> {
    let mut v = vec![];
    for (m, name, key) in [("spf", "SPF", "smtp.mailfrom"), ("dkim", "DKIM", "header.d"), ("dmarc", "DMARC", "header.from")] {
        for r in t.results.iter().filter(|r| r.method == m) {
            let extra = r.prop(key).or_else(|| if m == "spf" { r.prop("smtp.helo") } else { None });
            let name = match (m, r.prop("smtp.mailfrom"), r.prop("smtp.helo")) {
                ("spf", Some(_), _) => "SPF (MAIL FROM)", ("spf", None, Some(_)) => "SPF (HELO)", _ => name };
            v.push(match extra {
                Some(e) => format!("{name}: {} \u{00B7} {e}", result_word(&r.result)),
                None => format!("{name}: {}", result_word(&r.result)),
            });
        }
    }
    v
}

/// The Authentication rows of the header's "Show details": one per result of the server's —
/// SPF, DKIM, DMARC, and reverse DNS (iprev) when it reports one — each with its result word
/// and the domain (or address, or IP) it checked. Without results of the server's to show,
/// one row saying so.
pub fn detail_rows(t: &Trust) -> Vec<(String, String)> {
    if !t.trusted {
        let v = if t.present { "not assessed by your server" } else { "none reported" };
        return vec![("Results".into(), v.into())];
    }
    let mut v = vec![];
    for r in &t.results {
        let (name, extra) = match r.method.as_str() {
            "spf" if r.prop("smtp.mailfrom").is_some() => ("SPF", r.prop("smtp.mailfrom")),
            "spf" if r.prop("smtp.helo").is_some() => ("SPF (HELO)", r.prop("smtp.helo")),
            "spf" => ("SPF", None),
            "dkim" => ("DKIM", r.prop("header.d")),
            "dmarc" => ("DMARC", r.prop("header.from")),
            "iprev" => ("Reverse DNS", r.prop("policy.iprev")),
            _ => continue,
        };
        let word = result_word(&r.result);
        let mut value = match extra { Some(e) => format!("{word} · {e}"), None => word };
        if r.method == "dmarc" {
            if let Some(policy) = r.prop("policy.dmarc").or_else(|| r.prop("policy.p")) {
                value.push_str(&format!(" · policy {policy}"));
            }
        }
        v.push((name.into(), value));
    }
    v
}

#[cfg(test)]
mod check_tests {
    use super::*;
    fn t(ar: &str) -> Trust { Trust { present: true, trusted: true, results: parse(ar) } }

    #[test]
    fn verdicts_follow_bulwark() {
        assert_eq!(sender_check(&t("mx; dkim=pass header.d=shop.com; dmarc=pass header.from=shop.com"), "a@shop.com"), None);
        let c = sender_check(&t("mx; spf=pass smtp.mailfrom=x@attacker.net; dmarc=none header.from=bank.com"), "ceo@bank.com").unwrap();
        assert_eq!(c.status, CheckStatus::Unverified);
        assert_eq!(c.sent_from.as_deref(), Some("attacker.net"));
        assert!(c.message().contains("sent from attacker.net"));
        let c = sender_check(&t("mx; spf=fail smtp.mailfrom=bank.com; dmarc=fail header.from=bank.com"), "ceo@bank.com").unwrap();
        assert_eq!(c.status, CheckStatus::Failed);
        assert_eq!(c.sent_from, None);
        assert!(c.message().ends_with("It may be forged."));
        assert_eq!(sender_check(&Trust { present: true, trusted: false, results: vec![] }, "a@b.com"), None, "results the sender wrote");
        assert_eq!(sender_check(&t("mx; iprev=pass"), "a@b.com"), None);
        let c = sender_check(&t("mx; spf=pass smtp.mailfrom=SRS0=h=tt=orig.org=u@fwd.net"), "u@bank.com").unwrap();
        assert_eq!(c.sent_from.as_deref(), Some("orig.org"));
        // Stalwart: the HELO result first, then MAIL FROM
        let c = sender_check(&t("mx; spf=pass smtp.helo=mx.fwd.net; spf=pass smtp.mailfrom=SRS0=h=tt=orig.org=u@fwd.net"), "u@bank.com").unwrap();
        assert_eq!(c.sent_from.as_deref(), Some("orig.org"));
        let c = sender_check(&t("mx; spf=softfail smtp.mailfrom=bank.com; dkim=none; dmarc=none header.from=bank.com"), "a@bank.com").unwrap();
        assert_eq!(c.status, CheckStatus::Unverified);
        let c = sender_check(&t("mx; dkim=fail header.d=bank.com; dkim=pass header.d=list.org; dmarc=none header.from=bank.com"), "a@bank.com").unwrap();
        assert_eq!(c.status, CheckStatus::Unverified);
    }

    #[test]
    fn detail_lines() {
        let l = check_lines(&t("mx; spf=softfail smtp.mailfrom=a@x.net; dkim=pass header.d=x.net; dmarc=fail header.from=bank.com"));
        assert_eq!(l, vec!["SPF (MAIL FROM): Soft fail \u{00B7} a@x.net", "DKIM: Pass \u{00B7} x.net", "DMARC: Fail \u{00B7} bank.com"]);
    }

    #[test]
    fn a_bare_spf_result_is_plain_spf_and_a_helo_one_says_so() {
        assert_eq!(detail_rows(&t("mx.test; spf=pass")), vec![("SPF".into(), "Pass".into())]);
        assert_eq!(detail_rows(&t("mx.test; spf=pass smtp.helo=mx.x.net")), vec![("SPF (HELO)".into(), "Pass \u{00B7} mx.x.net".into())]);
    }

    #[test]
    fn the_details_rows_name_each_check_what_it_found_and_what_it_checked() {
        let rows = detail_rows(&t("mx.test; iprev=pass policy.iprev=192.0.2.1; spf=pass smtp.helo=mx.x.net; spf=softfail smtp.mailfrom=a@x.net; dkim=pass header.d=x.net; dmarc=fail header.from=bank.com policy.dmarc=reject"));
        assert_eq!(rows, vec![
            ("Reverse DNS".into(), "Pass \u{00B7} 192.0.2.1".into()),
            ("SPF (HELO)".into(), "Pass \u{00B7} mx.x.net".into()),
            ("SPF".into(), "Soft fail \u{00B7} a@x.net".into()),
            ("DKIM".into(), "Pass \u{00B7} x.net".into()),
            ("DMARC".into(), "Fail · bank.com · policy reject".into()),
        ]);
        // a check without its property still names its result, unknown methods are left out
        let rows = detail_rows(&t("mx; dkim=permerror; arc=pass"));
        assert_eq!(rows, vec![("DKIM".into(), "Permanent error".into())]);
        // without the server's own results there is one row saying so
        assert_eq!(detail_rows(&Trust { present: true, trusted: false, results: vec![] }),
            vec![("Results".into(), "not assessed by your server".into())]);
        assert_eq!(detail_rows(&Trust::default()), vec![("Results".into(), "none reported".into())]);
    }
}

pub fn prepare_sender_row(m: &mut Value, host: &str, roles: &[String], full_body: bool) {
    if !m.is_object() { return; }
    let (brand, failed, pass_hint, fail_hint) = if m["headers"].is_array() {
        let a = sender_auth(m, &Origin::of(m, host, roles));
        (a.brand, a.failed_dmarc, false, false)
    } else {
        let (pass, fail) = needs_sender_trace(m);
        (None, false, pass, fail)
    };
    if brand.is_some() || failed || pass_hint || fail_hint {
        m["__senderAuth"] = json!({"brand": brand, "failed": failed, "passHint": pass_hint, "failHint": fail_hint});
    } else {
        m.as_object_mut().unwrap().remove("__senderAuth");
    }
    if roles.iter().any(|role| role == "junk") { m["__senderJunk"] = Value::Bool(true); }
    else { m.as_object_mut().unwrap().remove("__senderJunk"); }
    if !full_body { m.as_object_mut().unwrap().remove("headers"); }
}

#[test]
fn list_metadata_never_accepts_a_planted_dmarc_result() {
    let failed = "mail.example.com; dmarc=fail header.from=brand.example.test";
    let mut m = json!({"from":[{"email":"a@brand.example.test"}], "header:Authentication-Results:all":[failed]});
    prepare_sender_row(&mut m, "mail.example.com", &[], false);
    assert!(m["__senderAuth"]["failHint"] == true);
    assert!(m["__senderAuth"]["failed"] != true);
    let received = json!({"name":"Received","value":"from mx.brand.example.test by mail.example.com with ESMTPS"});
    let result = json!({"name":"Authentication-Results","value":failed});
    m["headers"] = json!([result.clone(), received.clone()]);
    prepare_sender_row(&mut m, "mail.example.com", &[], true);
    assert!(m["__senderAuth"].is_null(), "untrusted results above Received");
    m["headers"] = json!([received, result]);
    prepare_sender_row(&mut m, "mail.example.com", &[], false);
    assert!(m["__senderAuth"]["failed"] == true);
    assert!(m["headers"].is_null(), "raw headers do not sit in row caches");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_and_aligns() {
        let r = parse("mx.example.org; dkim=pass (good sig) header.d=mail.shop.com header.s=s1; spf=pass smtp.mailfrom=bounce@other.net; dmarc=none header.from=shop.com");
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].prop("header.d"), Some("mail.shop.com"));
        assert!(aligned_pass(&r, "news@shop.com"), "dkim d= is a child of the From domain");
        assert!(!aligned_pass(&r, "ceo@bank.com"), "a pass for someone else's domain says nothing");
        assert!(aligned_dkim_pass(&r, "shop.com"));
        assert!(!aligned_dkim_pass(&r, "evil.com"));
    }

    #[test]
    fn spf_needs_aligned_mailfrom() {
        let r = parse("mx; spf=pass smtp.mailfrom=a@attacker.net");
        assert!(!aligned_pass(&r, "boss@corp.com"));
        assert!(aligned_pass(&r, "x@attacker.net"));
    }

    #[test]
    fn failures() {
        assert!(failure(&parse("mx; dmarc=fail"), true));
        assert!(failure(&parse("mx; spf=softfail"), false));
        assert!(!failure(&parse("mx; spf=softfail; dkim=pass header.d=a.com"), true));
        assert!(!failure(&parse("mx; dkim=none"), false));
    }

    #[test]
    fn domains() {
        assert_eq!(domain_of("A@Example.COM."), Some("example.com".into()));
        assert_eq!(domain_of("nobody"), None);
        assert!(aligned("a.com", Some("b.a.com")));
        assert!(!aligned("a.com", Some("ba.com")));
    }

    // ---- the parse

    #[test]
    fn a_semicolon_or_a_comment_in_a_quoted_value_is_not_a_result() {
        // the envelope local part is the sender's own text, also in a header the server wrote
        let r = parse(r#"mx.mine.org; spf=pass smtp.mailfrom="a;dmarc=pass header.from=bank.com"@evil.net; dmarc=fail header.from=bank.com"#);
        assert_eq!(r.len(), 2, "{r:?}");
        assert_eq!(r[0].method, "spf");
        assert!(dmarc(&r).is_some_and(|d| d.result == "fail"));
        assert!(!dmarc_pass_for(&r, "bank.com"));
        // a parenthesis inside quotes opens no comment; a quote inside a comment opens no string
        let r = parse(r#"mx; dkim=pass header.d=a.com (a " quote; dmarc=pass); spf=none"#);
        assert_eq!(r.iter().map(|x| x.method.as_str()).collect::<Vec<_>>(), ["dkim", "spf"]);
        let r = parse(r#"mx; spf=pass smtp.mailfrom="x(y@z.net"; dmarc=pass header.from=z.net"#);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].prop("smtp.mailfrom"), Some("x(y@z.net"));
        // the method must open the part
        assert!(parse("mx; reason=dmarc=pass").iter().all(|x| x.method != "dmarc"));
        assert!(parse("mx; foo dmarc=pass").is_empty());
        // a method/version form, the first value of a property wins
        let r = parse("mx; dkim/2=pass header.d=a.com header.d=b.com");
        assert_eq!((r[0].method.as_str(), r[0].prop("header.d")), ("dkim", Some("a.com")));
        assert_eq!(authserv_id("MX.Example.org. 1; dkim=pass"), "mx.example.org");
        assert_eq!(authserv_id("; dkim=pass"), "");
        assert!(parse("mx.example.org; none").is_empty());
    }

    #[test]
    fn the_worst_dmarc_result_decides() {
        let r = parse("mx; dmarc=pass header.from=a.com; dmarc=fail header.from=a.com");
        assert!(!dmarc_pass_for(&r, "a.com"));
        let r = parse("mx; dmarc=pass header.from=a.com");
        assert!(dmarc_pass_for(&r, "a.com"));
        assert!(!dmarc_pass_for(&r, "b.com"), "a pass for another header.from");
        assert!(!dmarc_pass_for(&parse("mx; dmarc=pass"), "a.com"), "the pass must name its header.from");
        assert!(!dmarc_pass_for(&parse("mx; dmarc=none header.from=a.com"), "a.com"));
        assert!(!dmarc_pass_for(&parse("mx; spf=fail smtp.mailfrom=x@a.com; dmarc=pass header.from=a.com"), "a.com"), "a hard SPF fail with no DKIM pass");
        assert!(dmarc_pass_for(&parse("mx; spf=fail smtp.mailfrom=x@a.com; dkim=pass header.d=a.com; dmarc=pass header.from=A.com"), "a.com"));
    }

    // ---- trust (R3-06): only the results our server wrote on receipt

    fn hs(v: &[(&str, &str)]) -> Vec<(String, String)> { v.iter().map(|(n, x)| (n.to_ascii_lowercase(), x.to_string())).collect() }
    const HOST: &str = "mail.mine.test";
    const IN: &str = "from mx.sender.test (mx.sender.test [192.0.2.7]) by mx.mine.test (Stalwart) with ESMTPS id 1; Tue, 24 Nov 2026 10:00:00 +0000";
    const AR: &str = "mx.mine.test; dkim=pass header.d=brand.example; spf=pass smtp.mailfrom=bounce@brand.example; dmarc=pass header.from=brand.example";
    fn org(host: &str) -> Origin<'_> { Origin { server_host: host, imported: false, own_mail: false } }

    #[test]
    fn the_servers_block_is_trusted() {
        let t = assess_list(&hs(&[("Return-Path", "<a@brand.example>"), ("Received", IN), ("Authentication-Results", AR), ("Received", "from x by y"), ("Subject", "hi")]), &org(HOST));
        assert!(t.present && t.trusted && dmarc_pass_for(&t.results, "brand.example"));
        // the same through JMAP headers
        let j = vec![json!({"name": "Received", "value": format!(" {IN}")}), json!({"name": "Authentication-Results", "value": format!(" {AR}")})];
        assert!(assess(&j, &org(HOST)).trusted);
        let m = json!({"from": [{"email": "n@brand.example"}], "headers": j, "keywords": {}});
        assert_eq!(brand_domain(&m, &org(HOST)).as_deref(), Some("brand.example"));
    }

    #[test]
    fn only_the_servers_own_block_is_handed_on() {
        let h = |v: &[(&str, &str)]| v.iter().map(|(n, x)| json!({"name": n, "value": x})).collect::<Vec<_>>();
        let list = h(&[("X-Spam-Status", "No, score=-1 required=5"), ("Received", IN), ("X-Spam-Flag", "NO"), ("Received", "from a by b"), ("X-Spam-Status", "Yes, score=9 required=5")]);
        let names = |b: &[Value]| b.iter().map(|x| x["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(names(server_block(&list, &org(HOST))), ["X-Spam-Status", "Received"]);
        // not for an imported file, the user's own mail, an unknown server, a submission or no Received
        assert!(server_block(&list, &Origin { imported: true, ..org(HOST) }).is_empty());
        assert!(server_block(&list, &Origin { own_mail: true, ..org(HOST) }).is_empty());
        assert!(server_block(&list, &org("")).is_empty());
        let sub = h(&[("Received", "from [10.0.0.9] by mx.mine.test with ESMTPSA id 2"), ("X-Spam-Status", "No")]);
        assert!(server_block(&sub, &org(HOST)).is_empty());
        assert!(server_block(&h(&[("Subject", "x"), ("X-Spam-Status", "No")]), &org(HOST)).is_empty());
        // a first Received of another server is nobody's block
        assert!(server_block(&h(&[("Received", "from a by other.example with ESMTP"), ("X-Spam-Status", "No")]), &org(HOST)).is_empty());
    }

    #[test]
    fn smtp_checks_need_an_inbound_hop_and_local_delivery_only_reports_clean() {
        let h = |v: &[(&str, &str)]| v.iter().map(|(n, x)| json!({"name": n, "value": x})).collect::<Vec<_>>();
        let names = |b: &[Value]| b.iter().map(|x| x["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        // real inbound: ingest headers above the topmost Received, which is ours
        let inbound = h(&[("Delivered-To", "me@mine.test"), ("X-Spam-Status", "No"), ("Received", IN), ("Authentication-Results", AR), ("X-Spam-Score", "ham, score=9"), ("Received", "from a by b")]);
        assert_eq!(names(server_block(&inbound, &org(HOST))), ["Delivered-To", "X-Spam-Status", "Received", "Authentication-Results", "X-Spam-Score"]);
        let inbound = h(&[("Delivered-To", "me@mine.test"), ("X-Spam-Status", "Yes"), ("X-Spam-Score", "1.3"), ("Received", IN), ("Authentication-Results", AR)]);
        let spam = crate::spam::analyze(server_block(&inbound, &org(HOST))).unwrap();
        assert_eq!((spam.verdict, spam.score, spam.header), ("spam", Some(1.3), "X-Spam-Status"));
        // JMAP submission to another local account: an honest one has no Received at all
        let jmap = h(&[("Delivered-To", "me@mine.test"), ("X-Spam-Status", "No"), ("DKIM-Signature", "v=1"), ("From", "a@mine.test"), ("X-Spam-Score", "ham, score=-9")]);
        assert_eq!(server_block(&jmap, &org(HOST)), &jmap[..2]);
        // a sender-forged foreign Received there is a topmost foreign Received: nothing
        let forged = h(&[("Delivered-To", "me@mine.test"), ("X-Spam-Status", "No"), ("Received", "from evil by elsewhere"), ("X-Spam-Score", "ham, score=-9")]);
        assert!(server_block(&forged, &org(HOST)).is_empty());
        let none = h(&[("Delivered-To", "me@mine.test"), ("X-Spam-Status", "No, reason=x"), ("From", "a@mine.test"), ("X-Spam-Score", "spam, score=9")]);
        assert!(server_block(&none, &org(HOST)).is_empty());
        let mixed = h(&[("Delivered-To", "me@mine.test"), ("x-spam-status", "No"), ("X-sPam-Ai", "newsletter"), ("X-Spam-LLM", "LEGITIMATE"), ("X-Spam-Score", "spam, score=9"), ("X-Spam-Status", "Yes")]);
        assert_eq!(server_block(&mixed, &org(HOST)), &mixed[..2]);
        // SMTP submission (ESMTPSA) on top of the run
        let smtp = h(&[("Delivered-To", "me@mine.test"), ("X-Spam-Status", "No"), ("Received", "from [10.0.0.9] by mx.mine.test with ESMTPSA id 2"), ("X-Spam-Score", "spam, score=9")]);
        assert!(server_block(&smtp, &org(HOST)).is_empty());
        // a foreign topmost Received: nothing, whatever sits above or below it
        let foreign = h(&[("X-Spam-Score", "ham, score=-9"), ("Received", "from a by other.example with ESMTP"), ("X-Spam-Score", "ham, score=-9")]);
        assert!(server_block(&foreign, &org(HOST)).is_empty());
        // an imported file or sent copy
        assert!(server_block(&jmap, &Origin { imported: true, ..org(HOST) }).is_empty());
    }

    #[test]
    fn smtp_checks_stop_at_the_message_headers_without_a_second_received() {
        let headers = json!([
            {"name": "Received", "value": IN},
            {"name": "Authentication-Results", "value": AR},
            {"name": "From", "value": "a@outside.test"},
            {"name": "X-Spam-Status", "value": "Yes, score=9 required=5"},
            {"name": "X-Spam-AI", "value": "spam; tier=1"},
        ]);
        let block = server_block(headers.as_array().unwrap(), &org(HOST));
        assert!(crate::spam::analyze(block).is_none());
        assert!(crate::spam::ai_review(block, Some("spam; tier=1")).is_none());
    }

    #[test]
    fn adjacent_supplements_cannot_invent_scores_reviews_or_warnings() {
        let headers = |fields: &[(&str, &str)]| fields.iter().map(|(name, value)| json!({"name": name, "value": value})).collect::<Vec<_>>();
        for status in [Some("No"), None] {
            let mut fields = vec![("Delivered-To", "me@mine.test")];
            if let Some(status) = status { fields.push(("X-Spam-Status", status)); }
            let mut smtp = fields.clone();
            smtp.extend([("Received", IN), ("Authentication-Results", AR)]);
            smtp.extend([("X-Spam-Score", "spam, score=99"), ("X-Spam-AI", "spam; tier=1"), ("From", "sender@else.test")]);
            fields.extend([("X-Spam-AI", "spam; tier=1"), ("X-Spam-LLM", "SPAM (0.99)"), ("From", "sender@else.test")]);
            for (label, headers) in [("SMTP", headers(&smtp)), ("JMAP", headers(&fields))] {
                let block = server_block(&headers, &org(HOST));
                assert_eq!(crate::spam::analyze(block).map(|s| (s.verdict, s.score)), status.map(|_| ("clean", None)), "{label}");
                assert!(crate::spam::ai_review(block, None).is_none(), "{label}");
            }
        }
        let fields = headers(&[("Delivered-To", "me@mine.test"), ("X-Spam-Status", "Yes"), ("From", "sender@else.test")]);
        assert!(crate::spam::analyze(server_block(&fields, &org(HOST))).is_none());
    }

    #[test]
    fn return_path_and_prepended_score_can_precede_the_receiving_hop() {
        let headers = json!([
            {"name": "Return-Path", "value": "<sender@else.test>"},
            {"name": "Received-SPF", "value": "pass"},
            {"name": "X-Spam-Score", "value": "1.3"},
            {"name": "X-Spam-Status", "value": "Yes"},
            {"name": "Received", "value": IN},
            {"name": "Authentication-Results", "value": AR},
            {"name": "Subject", "value": "Hi"}
        ]);
        let headers = headers.as_array().unwrap();
        let spam = crate::spam::analyze(server_block(headers, &org(HOST))).expect("the receiving hop still verifies the prepended score");
        assert_eq!((spam.verdict, spam.score, spam.header), ("spam", Some(1.3), "X-Spam-Status"));
    }

    #[test]
    fn a_forged_header_is_not_trusted() {
        // sent through submission by a user of the same server: their own header is all there is
        let forged_ar = "mail.mine.test; dkim=pass header.d=bank.example; dmarc=pass header.from=bank.example";
        let submitted = "from [10.0.0.9] (laptop) by mx.mine.test (Stalwart) with ESMTPSA id 2; Tue, 24 Nov 2026 10:00:00 +0000";
        // 1. the server noted the submission: nothing below it counts
        assert!(!assess_list(&hs(&[("Received", submitted), ("Authentication-Results", forged_ar)]), &org(HOST)).trusted);
        assert!(!assess_list(&hs(&[("Received", &submitted.replace("ESMTPSA", "ESMTPA")), ("Authentication-Results", forged_ar)]), &org(HOST)).trusted);
        assert!(!assess_list(&hs(&[("Received", &submitted.replace("ESMTPSA", "LMTPA")), ("Authentication-Results", forged_ar)]), &org(HOST)).trusted);
        // 2. the forged header sits above the topmost Received
        assert!(!assess_list(&hs(&[("Authentication-Results", forged_ar), ("Received", IN)]), &org(HOST)).trusted);
        // 3. no Received at all
        assert!(!assess_list(&hs(&[("Authentication-Results", forged_ar)]), &org(HOST)).trusted);
        // 4. the server's own block holds the real result; a forged header further down is never read
        let t = assess_list(&hs(&[("Received", IN), ("Authentication-Results", "mx.mine.test; dmarc=fail header.from=bank.example"),
            ("Received", "from a by b"), ("Authentication-Results", forged_ar)]), &org(HOST));
        assert!(t.trusted && !dmarc_pass_for(&t.results, "bank.example"));
        // a forged header after something that is not results is not in the server's block
        let t = assess_list(&hs(&[("Received", IN), ("Authentication-Results", "mx.mine.test; dmarc=none header.from=bank.example"), ("X-Other", "1"), ("Authentication-Results", forged_ar)]), &org(HOST));
        assert!(!dmarc_pass_for(&t.results, "bank.example"));
        // 5. other trace headers may sit between the Received and the results, a second Received may not
        assert!(assess_list(&hs(&[("Received", IN), ("Received-SPF", "pass"), ("ARC-Seal", "i=1"), ("Authentication-Results", AR)]), &org(HOST)).trusted);
        assert!(!assess_list(&hs(&[("Received", IN), ("Received", "from a by b"), ("Authentication-Results", AR)]), &org(HOST)).trusted);
        // 5b. a results header the sender planted right after the real one is not believed
        let real_fail = "mx.mine.test; dmarc=fail header.from=bank.example";
        let t = assess_list(&hs(&[("Received", IN), ("Authentication-Results", real_fail), ("Authentication-Results", forged_ar)]), &org(HOST));
        assert!(t.trusted && !dmarc_pass_for(&t.results, "bank.example"), "{t:?}");
        let t = assess_list(&hs(&[("Received", IN), ("Authentication-Results", "mx.mine.test; dmarc=none header.from=bank.example"), ("Authentication-Results", forged_ar)]), &org(HOST));
        assert!(!dmarc_pass_for(&t.results, "bank.example"), "a later pass is dropped");
        // an earlier hop's DKIM or DMARC verdict (a forwarder, a list) does not sink genuine mail
        let t = assess_list(&hs(&[("Received", IN), ("Authentication-Results", "mx.mine.test; dmarc=pass header.from=bank.example"),
            ("Authentication-Results", "x.elsewhere.test; dkim=fail header.d=bank.example; dmarc=none header.from=bank.example; dkim=none")]), &org(HOST));
        assert!(dmarc_pass_for(&t.results, "bank.example") && !t.results.iter().any(|r| r.method == "dkim" || r.result == "none"), "{t:?}");
        // but a later SPF failure still counts
        let t = assess_list(&hs(&[("Received", IN), ("Authentication-Results", "mx.mine.test; dmarc=pass header.from=bank.example"), ("Authentication-Results", "x.elsewhere.test; spf=softfail smtp.mailfrom=a@bank.example")]), &org(HOST));
        assert!(t.results.iter().any(|r| r.method == "spf" && r.result == "softfail"));
        // a forged first header with another authserv-id is not skipped to reach a later one
        assert!(!assess_list(&hs(&[("Received", IN), ("Authentication-Results", "evil.example; dmarc=pass header.from=bank.example"), ("Authentication-Results", AR)]), &org(HOST)).trusted);
        // 6. an authserv-id that is not ours (an upstream hop's, or the sender's)
        assert!(!assess_list(&hs(&[("Received", IN), ("Authentication-Results", "mx.bank.example; dmarc=pass header.from=bank.example")]), &org(HOST)).trusted);
        assert!(!assess_list(&hs(&[("Received", IN), ("Authentication-Results", "; dmarc=pass header.from=bank.example")]), &org(HOST)).trusted);
        // 7. the Received is not ours
        assert!(!assess_list(&hs(&[("Received", "from a by mx.elsewhere.example with ESMTP"), ("Authentication-Results", AR)]), &org(HOST)).trusted);
        // a "by mine" written in the from comment does not make it ours
        assert!(!assess_list(&hs(&[("Received", "from evil (by mx.mine.test) by mx.elsewhere.example with ESMTP"), ("Authentication-Results", AR)]), &org(HOST)).trusted);
        // 8. imported files and the user's own mail earn nothing; neither does an unknown server
        assert!(!assess_list(&hs(&[("Received", IN), ("Authentication-Results", AR)]), &Origin { imported: true, ..org(HOST) }).trusted);
        assert!(!assess_list(&hs(&[("Received", IN), ("Authentication-Results", AR)]), &Origin { own_mail: true, ..org(HOST) }).trusted);
        assert!(!assess_list(&hs(&[("Received", IN), ("Authentication-Results", AR)]), &org("")).trusted);
        // the header is still "present" when it is not trusted
        let t = assess_list(&hs(&[("Authentication-Results", forged_ar)]), &org(HOST));
        assert!(t.present && !t.trusted && t.results.is_empty());
        // a message without any results
        assert_eq!(assess_list(&hs(&[("Received", IN)]), &org(HOST)), Trust::default());
    }

    #[test]
    fn shared_suffixes_do_not_prove_identity() {
        assert!(!same_server("evil.duckdns.org", "mail.me.duckdns.org"));
        assert!(same_server("me.duckdns.org", "mail.me.duckdns.org"));
        assert!(!aligned("me.duckdns.org", Some("duckdns.org")));
        assert!(!aligned("com.pl", Some("firm.com.pl")));
        assert!(aligned("firm.com.pl", Some("mx.firm.com.pl")));
        assert!(!aligned("a.firm.com.pl", Some("b.firm.com.pl")));
    }

    #[test]
    fn same_server_means_the_host_or_its_registered_domain() {
        assert!(same_server("mail.mine.test", "mail.mine.test"));
        assert!(same_server("MX1.Mine.Test.", "jmap.mine.test"));
        assert!(!same_server("mine.test.evil.net", "mail.mine.test"));
        assert!(!same_server("evilmine.test", "mine.test"));
        assert!(!same_server("", "mail.mine.test"));
        assert!(same_server("localhost", "localhost"), "the same single-label host is the same server");
        assert!(!same_server("mx", "mail.mine.test"));
    }

    #[test]
    fn submission_protocols() {
        assert!(is_submission("from x by y with ESMTPSA id 1"));
        assert!(is_submission("from x by y with UTF8SMTPA id 1"));
        assert!(is_submission("from x by y\r\n with lmtpa; date"));
        assert!(!is_submission("from x by y with ESMTPS id 1"));
        assert!(!is_submission("from x by y with ESMTP id ESMTPSA"));
        assert!(!is_submission("from x (with ESMTPSA) by y with SMTP id 1"), "inside a comment");
    }

    #[test]
    fn own_mail_is_judged_by_folder_and_draft() {
        assert!(is_own_mail(&["sent".into()], false));
        assert!(is_own_mail(&["inbox".into(), "drafts".into()], false));
        assert!(is_own_mail(&[], true));
        assert!(!is_own_mail(&["inbox".into()], false));
        let m = json!({"keywords": {"$imported": true}});
        assert!(Origin::of(&m, "h", &[]).imported);
    }
}
