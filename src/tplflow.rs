//! Templates in the composer: inserting one (its {{placeholders}} are filled first, Bulwark
//! components/templates/placeholder-fill-modal.tsx and the picker in template-picker.tsx) and
//! saving the draft as a template (quick-save-template-dialog.tsx). The pure parts of templates
//! are in `templates.rs`; this is the step between a template and the composer.
use crate::{rte, templates};
use serde_json::Value;
use std::collections::HashMap;

/// What goes into the composer for a template.
#[derive(Debug, PartialEq)]
pub struct Rendered {
    pub subject: String,
    pub body: String,
    pub html: bool,
}

/// Fill a template (an empty `values` leaves it as written, like Bulwark's "Insert as written")
/// and match it to the draft's format: an HTML body goes into a plain-text draft as its text.
/// An HTML body goes through the mail sanitiser again, whatever stored it.
pub fn render(t: &Value, values: &HashMap<String, String>, plain_draft: bool) -> Rendered {
    let html = t["isHTML"] == true;
    let (subject, body) = (t["subject"].as_str().unwrap_or(""), t["body"].as_str().unwrap_or(""));
    let fill = !values.is_empty();
    let subject = if fill { templates::substitute(subject, values, false) } else { subject.to_string() };
    let body = if fill { templates::substitute(body, values, html) } else { body.to_string() };
    if !html { return Rendered { subject, body, html: false }; }
    let body = templates::clean_html(&body);
    if plain_draft { Rendered { subject, body: rte::html::html_text(&body), html: false } } else { Rendered { subject, body, html: true } }
}

/// The dialog's preview: the body with the values filled in, as text.
pub fn preview(t: &Value, values: &HashMap<String, String>) -> String {
    let r = render(t, values, true);
    let p: String = r.body.trim().chars().take(400).collect();
    p
}

/// What a template changes in the composer besides the body (inserted at the caret by `apply`):
/// the subject when the draft has none, the default recipients of a new message, the identity.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Applied {
    pub subject: Option<String>,
    pub to: Option<String>,
    pub cc: Option<String>,
    pub bcc: Option<String>,
    pub identity: Option<String>,
}

/// Put a template into the composer: the body goes in at the caret; the rest is returned.
/// `subject_empty`: the draft has no subject yet. A reply or forward keeps the people it is
/// addressed to (email-composer.tsx handleTemplateSelect).
pub fn apply(t: &Value, values: &HashMap<String, String>, plain_draft: bool, subject_empty: bool) -> Applied {
    let r = render(t, values, plain_draft);
    let blocks = if r.html { rte::html::import(&r.body) } else { rte::html::import_text(&r.body) };
    let mut blocks = blocks;
    rte::embed_template_images(&mut blocks);
    rte::with(|e| e.insert_template_blocks(blocks));
    applied(t, &r, subject_empty)
}

/// Fields inserted alongside the body, shared by the text area and the RTE.
pub fn applied(t: &Value, r: &Rendered, subject_empty: bool) -> Applied {
    let addrs = |k: &str| t["defaultRecipients"][k].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let new = crate::compose::is_new_message();
    let some = |s: String| (new && !s.is_empty()).then_some(s);
    Applied {
        subject: (subject_empty && !r.subject.is_empty()).then(|| r.subject.clone()),
        to: some(addrs("to")),
        cc: some(addrs("cc")),
        bcc: some(addrs("bcc")),
        identity: t["identityId"].as_str().map(String::from),
    }
}

/// The placeholders of a template and the values the fill-in starts with: the built-in ones
/// (date, the sender's name), else the template's own defaults. Empty when there is nothing to
/// fill (the template goes straight in).
pub fn fill_values(t: &Value, sender_name: &str) -> (Vec<String>, HashMap<String, String>) {
    let html = t["isHTML"] == true;
    let (subject, body) = (t["subject"].as_str().unwrap_or(""), t["body"].as_str().unwrap_or(""));
    let names = templates::template_placeholders(subject, body, html);
    if names.is_empty() { return (names, HashMap::new()); }
    let auto = templates::auto_fill(chrono::Local::now(), sender_name);
    let defaults = templates::placeholder_defaults(subject, body, html);
    let values: HashMap<String, String> = names.iter().map(|n| {
        let v = auto.get(n).filter(|v| !v.is_empty()).or_else(|| defaults.get(n)).cloned().unwrap_or_default();
        (n.clone(), v)
    }).collect();
    (names, values)
}

/// The draft as the template stores it: the composer's HTML (through the sanitiser), or its text
/// when the draft is plain. Recipients are not kept (Bulwark's quick save leaves them out).
/// Inline (cid) images are left out, as they cannot live in an 8 KB entry: the flag says some were.
pub fn draft_fields(plain: bool, subject: &str, name: &str) -> (templates::Fields, bool) {
    let html = !plain;
    let mut d = rte::doc();
    // the quoted original a reply or forward carries is not part of what the user wrote, nor is
    // the line that introduces it ("On ... wrote:", the forward's header block), as when saving
    // from the reader (`message_fields`; Bulwark lib/template-from-email.ts)
    strip_quote_blocks(&mut d.blocks);
    let before = d.blocks.len();
    d.blocks.retain(|b| !matches!(&b.kind, rte::model::Kind::Image(i) if i.cid.is_some()));
    let dropped = d.blocks.len() != before;
    let body = if html { rte::html::export(&d) } else { rte::html::to_text(&d) };
    (templates::Fields { name: name.to_string(), subject: subject.to_string(), body, html, ..Default::default() }, dropped)
}

/// The most header paragraphs a forward's intro has (From, Date, Subject, To, Cc, each its own
/// paragraph once a draft is reopened).
const MAX_FORWARD_HEADERS: usize = 8;

/// Takes the quoted originals out of a composer document, each with only the intro the composer
/// writes above it: a reply's one attribution paragraph ("On ... wrote:"), a forward's header
/// paragraphs when a "---------- Forwarded message ----------" paragraph tops them. The user's own
/// lines ("Order: 1234", "Tel: ..." of a signature) stay.
fn strip_quote_blocks(blocks: &mut Vec<rte::model::Block>) {
    use rte::model::{Block, Kind};
    let lines = |b: &Block| -> Option<Vec<String>> {
        if !matches!(b.kind, Kind::Para) || b.is_empty() { return None; }
        Some(b.text().lines().filter(|l| !l.trim().is_empty()).map(String::from).collect())
    };
    let is_attribution = |b: &Block| lines(b).is_some_and(|l| l.len() == 1 && attribution(&l[0]));
    let is_forward_line = |b: &Block| lines(b).is_some_and(|l| l.len() == 1 && forward_line(&l[0]));
    let is_headers = |b: &Block| lines(b).is_some_and(|l| !l.is_empty() && l.iter().all(|x| header_line(x)));
    let mut keep = vec![true; blocks.len()];
    for (i, b) in blocks.iter().enumerate() {
        let Kind::Quoted { cite, .. } = b.kind else { continue };
        keep[i] = false;
        if cite {
            if i > 0 && keep[i - 1] && is_attribution(&blocks[i - 1]) { keep[i - 1] = false; }
            continue;
        }
        let mut j = i;
        while j > 0 && i - j < MAX_FORWARD_HEADERS && keep[j - 1] && is_headers(&blocks[j - 1]) { j -= 1; }
        if j > 0 && keep[j - 1] && is_forward_line(&blocks[j - 1]) {
            for k in &mut keep[j - 1..i] { *k = false; }
        }
    }
    let mut k = keep.into_iter();
    blocks.retain(|_| k.next().unwrap_or(true));
}

const MAX_ATTRIBUTION: usize = 500;

/// What introduces a quote: a line ending with a colon ("On Mon, Ann wrote:", "Le ... a écrit :").
fn attribution(line: &str) -> bool {
    let t = line.trim();
    t.ends_with(':') && t.chars().count() <= MAX_ATTRIBUTION
}

/// A forward's header line in every language: "---------- Forwarded message ----------".
fn forward_line(line: &str) -> bool {
    let t = line.trim();
    let inner = t.trim_start_matches('-');
    let lead = t.len() - inner.len();
    let core = inner.trim_end_matches('-');
    let trail = inner.len() - core.len();
    lead >= 3 && trail >= 3 && !core.trim().is_empty()
}

/// "From: x", "Date: y": a short label, a colon, something after it (any language).
fn header_line(line: &str) -> bool {
    let t = line.trim_start();
    let mut chars = t.chars();
    if !chars.next().is_some_and(char::is_alphabetic) { return false; }
    let mut n = 0;
    for c in chars.by_ref() {
        if c == ':' { return chars.any(|c| !c.is_whitespace()); }
        n += 1;
        if n > 30 || !(c.is_alphabetic() || ('\u{300}'..='\u{36f}').contains(&c) || matches!(c, ' ' | '.' | '-')) { return false; }
    }
    false
}

/// Whether the lines from `from` on are a forwarded message's header block (From, Date, Subject
/// ... in any language): two header lines with an address among them, or three.
fn starts_header_block(lines: &[String], from: usize) -> bool {
    let (mut count, mut address) = (0, false);
    for l in lines.iter().skip(from).take_while(|l| header_line(l)) {
        count += 1;
        address |= l.contains('@');
    }
    count >= 3 || (count >= 2 && address)
}

/// A plain-text message without its quoted original: a forwarded message from its separator line
/// on, or the trailing run of "> " lines with the attribution line before it. A "-- " signature
/// after the quote stays. Kept whole when the quote is all there is (Bulwark stripPlainTextQuotes).
pub fn strip_plain_quotes(text: &str) -> String {
    if text.is_empty() { return String::new(); }
    let lines: Vec<String> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect();
    let blank = |l: &str| l.trim().is_empty();
    let join = |part: &[String]| part.join("\n").trim_end().to_string();
    let forward = lines.iter().enumerate().position(|(i, l)| forward_line(l) && starts_header_block(&lines, i + 1));
    if let Some(f) = forward.filter(|f| *f > 0 && lines[..*f].iter().any(|l| !blank(l))) { return join(&lines[..f]); }
    let is_quote = |l: &str| l.trim_start().starts_with('>');
    let Some(end) = lines.iter().rposition(|l| is_quote(l)) else { return text.to_string() };
    // only blank lines or a "-- " signature may follow; else the reply is interleaved
    let mut in_signature = false;
    for l in &lines[end + 1..] {
        if in_signature || blank(l) { continue; }
        if l.trim() == "--" { in_signature = true; continue; }
        return text.to_string();
    }
    let mut start = end;
    for i in (0..end).rev() {
        if is_quote(&lines[i]) { start = i; } else if !blank(&lines[i]) { break; }
    }
    let mut cut = start;
    for i in (0..start).rev() {
        if blank(&lines[i]) { continue; }
        if attribution(&lines[i]) { cut = i; }
        break;
    }
    if !lines[..cut].iter().any(|l| !blank(l)) { return text.to_string(); }
    let before = join(&lines[..cut]);
    let after = join(&lines[end + 1..]);
    let after = after.trim_start_matches(|c: char| c == '\n' || c == '\r' || c == ' ' || c == '\t');
    if after.trim().is_empty() { before } else { format!("{before}\n\n{after}") }
}

/// A message's HTML as a template keeps it. Like the reader's fold: the first quote (blockquote)
/// goes with the attribution above it, and with everything after it when only more quote follows;
/// a reply or signature below it stays. A forward goes from its "---------- Forwarded message"
/// header on. Without inline (cid) images, which cannot live in an 8 KB entry (the flag says some
/// were). Kept whole when the quote is all there is. Through the sanitiser again.
pub fn strip_quoted_html(html: &str) -> (String, bool) {
    use rte::model::{Block, Kind};
    let original = rte::html::import(html);
    let visible = |b: &Block| !matches!(b.kind, Kind::Para) || !b.text().trim().is_empty();
    let is_quote = |b: &Block| matches!(b.kind, Kind::Quote | Kind::Quoted { .. });
    let mut blocks = original.clone();
    // a forward: from its header on
    // (only outside quote blocks: a quoted forward is the quote's)
    let mut lines: Vec<String> = Vec::new();
    let mut origin: Vec<usize> = Vec::new();
    for (i, b) in blocks.iter().enumerate().filter(|(_, b)| !is_quote(b)) {
        for l in b.text().split('\n') { lines.push(l.to_string()); origin.push(i); }
    }
    let forward = (0..lines.len()).find(|&i| forward_line(&lines[i]) && starts_header_block(&lines, i + 1)).map(|i| origin[i]);
    if let Some(f) = forward {
        // a forward with nothing written above it is the message: kept whole
        if blocks[..f].iter().any(visible) { blocks.truncate(f); }
    } else if let Some(first) = blocks.iter().position(is_quote) {
        let mut run_end = first;
        while run_end < blocks.len() && is_quote(&blocks[run_end]) { run_end += 1; }
        // the attribution line before the quote goes with it
        let mut head = first;
        if let Some(p) = (0..first).rev().find(|&p| visible(&blocks[p])) {
            if matches!(blocks[p].kind, Kind::Para) {
                let text = blocks[p].text();
                if !text.contains('\n') && attribution(&text) { head = p; }
                else if let Some(cut) = text.rfind('\n').filter(|c| attribution(&text[c + 1..])) {
                    // the attribution shares its paragraph: only its line goes
                    let mut seen = 0;
                    for r in blocks[p].runs.iter_mut() {
                        let len = r.text.len();
                        if seen >= cut { r.text.clear(); } else if seen + len > cut { r.text.truncate(cut - seen); }
                        seen += len;
                    }
                    blocks[p].runs.retain(|r| !r.text.is_empty());
                }
            }
        }
        let only_quote_after = blocks[run_end..].iter().all(|b| is_quote(b) || !visible(b));
        let end = if only_quote_after { blocks.len() } else { run_end };
        blocks.drain(head..end);
    }
    let empty = |b: &Block| matches!(b.kind, Kind::Para) && b.text().trim().is_empty();
    while blocks.last().is_some_and(empty) { blocks.pop(); }
    // never the whole message away
    if !blocks.iter().any(visible) { blocks = original; }
    let before = blocks.len();
    blocks.retain(|b| !matches!(&b.kind, Kind::Image(i) if i.cid.is_some()));
    let dropped = blocks.len() != before;
    (templates::clean_html(&rte::html::export(&rte::model::Doc { blocks })), dropped)
}

/// Whether message `m` is the user's own: in Sent or Drafts (by the roles of its own mailboxes),
/// or from one of their addresses (Bulwark isOwnMail). A folder is no evidence: the message is
/// the one asked about, wherever the list showed it.
pub fn is_own_mail(m: &Value, own_addresses: &[String], role_of: impl Fn(&str) -> String) -> bool {
    let in_own_folder = m["mailboxIds"].as_object().is_some_and(|ids| ids.keys().any(|id| matches!(role_of(id).as_str(), "sent" | "drafts")));
    if in_own_folder { return true; }
    let from = m["from"][0]["email"].as_str().unwrap_or("").to_lowercase();
    !from.is_empty() && own_addresses.iter().any(|a| a.to_lowercase() == from)
}

/// The template "Save as template" makes of a message `m` read in full: its subject without
/// Re:/Fwd: prefixes, its body without the quoted original, and, for the user's own mail only,
/// its recipients (who received somebody else's mail says nothing about the next one).
pub fn message_fields(m: &Value, own: bool, name: &str) -> (templates::Fields, bool) {
    let subject = crate::reader::strip_subject_prefixes(m["subject"].as_str().unwrap_or(""));
    let list = |k: &str| -> Vec<String> {
        if !own { return Vec::new(); }
        m[k].as_array().map(|a| a.iter().filter_map(|x| {
            let email = x["email"].as_str().filter(|e| !e.is_empty())?;
            Some(crate::compose::format_recipient(x["name"].as_str().unwrap_or(""), email))
        }).collect()).unwrap_or_default()
    };
    let (to, cc, bcc) = (list("to"), list("cc"), list("bcc"));
    let (body, html, dropped) = if crate::compose::is_plain_draft(m) {
        (strip_plain_quotes(&crate::compose::text_of(m)), false, false)
    } else {
        let (h, _) = crate::compose::quoted_of(m);
        let (body, dropped) = strip_quoted_html(&h);
        (body, true, dropped)
    };
    (templates::Fields { name: name.to_string(), subject, body, html, to, cc, bcc, ..Default::default() }, dropped)
}

/// "Save as template": check the name and the entry, then store it. The status text when done.
pub fn save_draft(c: &crate::jmap::Client, name: &str, plain: bool, subject: &str) -> Result<String, String> {
    if let Some(e) = templates::validate_name(name) { return Err(e.to_string()); }
    let (f, dropped) = draft_fields(plain, subject, name);
    save_fields(c, &f, dropped)
}

pub fn save_fields(c: &crate::jmap::Client, f: &templates::Fields, dropped: bool) -> Result<String, String> {
    templates::build(None, f, "1970-01-01T00:00:00.000Z", || "x".into())?;
    if !templates::supported(c) {
        return Err("This server keeps no metadata, so it cannot store templates (Stalwart 1.0 or later does).".into());
    }
    match templates::save(c, None, f) {
        Ok(()) if dropped => Ok("Saved as template (images are not saved in templates)".into()),
        Ok(()) => Ok("Saved as template".into()),
        Err(e) => Err(format!("Template not saved: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn vals(p: &[(&str, &str)]) -> HashMap<String, String> { p.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() }

    #[test]
    fn rich_draft_quick_save_keeps_formatting_plain_keeps_text() {
        crate::rte::set_doc(rte::model::Doc { blocks: rte::html::import("<p>Hi <strong>Ann</strong></p><ul><li>one</li></ul>") });
        let (f, dropped) = draft_fields(false, "S", "n");
        assert!(f.html && !dropped && f.body.contains("<strong>Ann</strong>") && f.body.contains("<li"), "{}", f.body);
        let (f, _) = draft_fields(true, "S", "n");
        assert!(!f.html && !f.body.contains('<') && f.body.contains("Hi Ann"), "{}", f.body);
    }

    #[test]
    fn renders_text_and_html_templates() {
        let t = json!({"subject": "Hi {{name}}", "body": "Dear {{name}} <3", "isHTML": false});
        let r = render(&t, &vals(&[("name", "Ann")]), false);
        assert_eq!((r.subject.as_str(), r.body.as_str(), r.html), ("Hi Ann", "Dear Ann <3", false));
        // no values: as written
        assert_eq!(render(&t, &HashMap::new(), false).body, "Dear {{name}} <3");
        let h = json!({"subject": "", "body": "<p>Hi {{name}}</p><script>x()</script>", "isHTML": true});
        let r = render(&h, &vals(&[("name", "A<b>")]), false);
        assert!(r.html && r.body.contains("Hi A&lt;b&gt;") && !r.body.contains("script"), "{}", r.body);
        // into a plain draft it becomes text
        let r = render(&h, &vals(&[("name", "Ann")]), true);
        assert!(!r.html && r.body.contains("Hi Ann") && !r.body.contains('<'));
    }

    #[test]
    fn plain_message_keeps_interleaved_replies_and_a_signature() {
        let text = "Thanks, see below.\n\nOn Mon, Ann wrote:\n> old line\n> older\n\n";
        assert_eq!(strip_plain_quotes(text), "Thanks, see below.");
        // an attribution split over a blank line, and a signature after the quote
        let text = "Yes.\n\nOn Mon, Ann wrote:\n\n> q\n\n-- \nBo";
        assert_eq!(strip_plain_quotes(text), "Yes.\n\n-- \nBo");
        // interleaved: a reply after the quote keeps everything
        let text = "On Mon, Ann wrote:\n> q1\nanswer\n> q2\nanswer 2";
        assert_eq!(strip_plain_quotes(text), text);
        // the quote is all there is
        let text = "> only quoted";
        assert_eq!(strip_plain_quotes(text), text);
    }

    #[test]
    fn plain_forward_goes_from_its_header_on() {
        let text = "FYI\n\n---------- Forwarded message ----------\nFrom: Ann <a@x.test>\nDate: Mon\nSubject: Hi\n\nbody";
        assert_eq!(strip_plain_quotes(text), "FYI");
        // a dashed heading without a header block is text
        let text = "Intro\n--- Agenda ---\n1. one";
        assert_eq!(strip_plain_quotes(text), text);
        // nothing before the forward: whole
        let text = "---------- Forwarded message ----------\nFrom: Ann <a@x.test>\nDate: Mon\nSubject: Hi\n\nbody";
        assert_eq!(strip_plain_quotes(text), text);
    }

    #[test]
    fn html_message_loses_trailing_quote_but_keeps_what_follows_it() {
        let h = "<p>Thanks.</p><p>On Mon, Ann wrote:</p><blockquote><p>old</p></blockquote>";
        let (body, dropped) = strip_quoted_html(h);
        assert!(body.contains("Thanks.") && !body.contains("old") && !body.contains("wrote"), "{body}");
        assert!(!dropped);
        // bottom-posted: the reply and signature after the quote stay
        let h = "<p>On Mon, Ann wrote:</p><blockquote><p>old</p></blockquote><p>my answer</p><p>Bo</p>";
        let (body, _) = strip_quoted_html(h);
        assert!(body.contains("my answer") && body.contains("Bo") && !body.contains("old"), "{body}");
        // the quote is all there is: kept whole
        let (body, _) = strip_quoted_html("<blockquote><p>only this</p></blockquote>");
        assert!(body.contains("only this"), "{body}");
        let (body, dropped) = strip_quoted_html("<p>Hi</p><img src=\"cid:a@b\">");
        assert!(dropped && !body.contains("cid:"), "{body}");
    }

    #[test]
    fn html_forward_with_nothing_above_is_kept_whole_and_quoted_forwards_are_the_quotes() {
        let h = "<p>---------- Forwarded message ----------</p><p>From: Ann &lt;a@x.test&gt;</p><p>Date: Mon</p><p>Subject: Hi</p><p>original text</p>";
        let (body, _) = strip_quoted_html(h);
        assert!(body.contains("Forwarded message") && body.contains("original text"), "{body}");
        // a forward header inside a quote does not cut the reply above it
        let h = "<p>Thanks.</p><p>On Mon, Ann wrote:</p><blockquote><p>---------- Forwarded message ----------</p><p>From: Ann &lt;a@x.test&gt;</p><p>Date: Mon</p><p>Subject: Hi</p></blockquote><p>my reply</p>";
        let (body, _) = strip_quoted_html(h);
        assert!(body.contains("Thanks.") && body.contains("my reply") && !body.contains("Forwarded"), "{body}");
    }

    #[test]
    fn html_attribution_sharing_a_paragraph_loses_only_its_line() {
        let h = "<p>Thanks.<br>On Mon, Ann wrote:</p><blockquote><p>old</p></blockquote>";
        let (body, _) = strip_quoted_html(h);
        assert!(body.contains("Thanks.") && !body.contains("wrote") && !body.contains("old"), "{body}");
    }

    #[test]
    fn html_forward_goes_from_its_header_on() {
        let h = "<p>FYI</p><p>---------- Forwarded message ----------</p><p>From: Ann &lt;a@x.test&gt;</p><p>Date: Mon</p><p>Subject: Hi</p><p>original text</p>";
        let (body, _) = strip_quoted_html(h);
        assert!(body.contains("FYI") && !body.contains("original") && !body.contains("Forwarded"), "{body}");
        // mdmail's own forward: one header paragraph of three lines
        let h = "<p>FYI</p><p>---------- Forwarded message ----------</p><p>From: Ann<br>Date: Mon<br>Subject: Hi</p><p>original text</p>";
        let (body, _) = strip_quoted_html(h);
        assert!(body.contains("FYI") && !body.contains("original"), "{body}");
    }

    #[test]
    fn own_mail_is_told_by_the_messages_own_folders_or_its_sender() {
        let role = |id: &str| if id == "mb-sent" { "sent".to_string() } else { "inbox".to_string() };
        let me = vec!["Me@Example.test".to_string()];
        assert!(is_own_mail(&json!({"mailboxIds": {"mb-sent": true}, "from": [{"email": "x@y.test"}]}), &me, role));
        assert!(is_own_mail(&json!({"mailboxIds": {"mb-in": true}, "from": [{"email": "me@example.test"}]}), &me, role));
        assert!(!is_own_mail(&json!({"mailboxIds": {"mb-in": true}, "from": [{"email": "ann@y.test"}]}), &me, role));
    }

    #[test]
    fn message_template_strips_prefixes_and_keeps_recipients_of_own_mail_only() {
        let m = json!({"subject": "Re: Fwd: Weekly report", "to": [{"name": "Ann", "email": "ann@example.test"}], "cc": [{"email": "bo@example.test"}],
            "htmlBody": [{"partId": "1", "type": "text/plain"}], "textBody": [{"partId": "1", "type": "text/plain"}],
            "bodyValues": {"1": {"value": "Numbers attached.\n> quoted"}}});
        let (f, dropped) = message_fields(&m, true, "Report");
        assert_eq!((f.subject.as_str(), f.body.as_str(), f.html, dropped), ("Weekly report", "Numbers attached.", false, false));
        assert_eq!(f.to, ["Ann <ann@example.test>"]);
        assert_eq!(f.cc, ["bo@example.test"]);
        let (f, _) = message_fields(&m, false, "Report");
        assert!(f.to.is_empty() && f.cc.is_empty() && f.bcc.is_empty());
    }

    #[test]
    fn preview_is_filled_text() {
        let t = json!({"subject": "", "body": "Hello {{n}}", "isHTML": false});
        assert_eq!(preview(&t, &vals(&[("n", "Bo")])), "Hello Bo");
    }
}
