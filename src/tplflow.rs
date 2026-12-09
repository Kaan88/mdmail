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
    rte::insert_blocks(blocks);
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
    let before = d.blocks.len();
    d.blocks.retain(|b| !matches!(&b.kind, rte::model::Kind::Image(i) if i.cid.is_some()));
    let dropped = d.blocks.len() != before;
    let body = if html { rte::html::export(&d) } else { rte::html::to_text(&d) };
    (templates::Fields { name: name.to_string(), subject: subject.to_string(), body, html, ..Default::default() }, dropped)
}

/// A reply attribution line ("On Monday, Ann wrote:") in the languages the quote markers of
/// the common mail clients come in.
fn attribution(line: &str) -> bool {
    let t = line.trim().to_lowercase();
    t.len() < 300 && ["wrote:", "schrieb:", "a \u{e9}crit :", "a \u{e9}crit:", "escribi\u{f3}:", "ha scritto:", "yazd\u{131}:", "skrev:", "schreef:"]
        .iter().any(|e| t.ends_with(e))
}

/// A plain-text message without the quoted original of a reply or forward: the "> " lines, the
/// attribution line above them and everything after an "-----Original Message-----" rule
/// (Bulwark stripPlainTextQuotes).
pub fn strip_plain_quotes(text: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("-----") && t.to_lowercase().contains("original message") { break; }
        if t.starts_with('>') {
            if kept.last().is_some_and(|l| attribution(l)) { kept.pop(); }
            continue;
        }
        kept.push(line);
    }
    while kept.last().is_some_and(|l| l.trim().is_empty()) { kept.pop(); }
    kept.join("\n")
}

/// A message's HTML as a template keeps it: without its quoted original (the first blockquote
/// and what follows it) and the attribution above it, without inline (cid) images, which
/// cannot live in an 8 KB entry (the flag says some were). Through the sanitiser again.
pub fn strip_quoted_html(html: &str) -> (String, bool) {
    use rte::model::Kind;
    let mut blocks = rte::html::import(html);
    if let Some(i) = blocks.iter().position(|b| matches!(b.kind, Kind::Quote | Kind::Quoted { .. })) { blocks.truncate(i); }
    let before = blocks.len();
    blocks.retain(|b| !matches!(&b.kind, Kind::Image(i) if i.cid.is_some()));
    let dropped = blocks.len() != before;
    let empty = |b: &rte::model::Block| matches!(b.kind, Kind::Para) && b.text().trim().is_empty();
    while blocks.last().is_some_and(empty) { blocks.pop(); }
    if blocks.last().is_some_and(|b| matches!(b.kind, Kind::Para) && attribution(&b.text())) { blocks.pop(); }
    while blocks.last().is_some_and(empty) { blocks.pop(); }
    (templates::clean_html(&rte::html::export(&rte::model::Doc { blocks })), dropped)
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
    fn plain_message_loses_its_quoted_original_and_attribution() {
        let text = "Thanks, see below.\n\nOn Mon, Ann wrote:\n> old line\n> older\n\n";
        assert_eq!(strip_plain_quotes(text), "Thanks, see below.");
        assert_eq!(strip_plain_quotes("Hi\n-----Original Message-----\nFrom: x"), "Hi");
    }

    #[test]
    fn html_message_loses_quote_and_inline_images() {
        let h = "<p>Thanks.</p><p>On Mon, Ann wrote:</p><blockquote><p>old</p></blockquote><p>tail</p>";
        let (body, dropped) = strip_quoted_html(h);
        assert!(body.contains("Thanks.") && !body.contains("old") && !body.contains("wrote") && !body.contains("tail"), "{body}");
        assert!(!dropped);
        let (body, dropped) = strip_quoted_html("<p>Hi</p><img src=\"cid:a@b\">");
        assert!(dropped && !body.contains("cid:"), "{body}");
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
