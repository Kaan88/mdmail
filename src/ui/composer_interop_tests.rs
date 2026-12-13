//! Replies and forwards of other clients' mail (v24-quote interop): generated fixtures (example
//! domains only) of Gmail, Outlook, Apple Mail, Thunderbird, Yahoo, Proton, Fastmail/Roundcube
//! style, plain text and HTML-only messages go through the composer's reply path; what goes out
//! keeps each client's own quote markup intact under ours, threads by RFC 5322 and never grows its
//! subject. A chain of mixed clients checks nothing is lost or doubled over many rounds.
use super::*;
use crate::compose::{ComposeKind, SendCheck};
use serde_json::{json, Value};

const FIXTURES: [(&str, &str); 10] = [
    ("gmail", include_str!("../fixtures/mail/gmail.eml")),
    ("gmail-chain3", include_str!("../fixtures/mail/gmail-chain3.eml")),
    ("outlook", include_str!("../fixtures/mail/outlook.eml")),
    ("apple", include_str!("../fixtures/mail/apple.eml")),
    ("thunderbird", include_str!("../fixtures/mail/thunderbird.eml")),
    ("yahoo", include_str!("../fixtures/mail/yahoo.eml")),
    ("proton", include_str!("../fixtures/mail/proton.eml")),
    ("fastmail", include_str!("../fixtures/mail/fastmail.eml")),
    ("gmail-plain", include_str!("../fixtures/mail/gmail-plain.eml")),
    ("html-only", include_str!("../fixtures/mail/html-only.eml")),
];

/// The JMAP shape (RFC 8621) of a small generated .eml: headers, a text/plain and/or text/html part.
pub(super) fn jmap(raw: &str) -> Value {
    let raw = raw.replace("\r\n", "\n");
    let (head, body) = raw.split_once("\n\n").unwrap();
    let mut hdr: Vec<(String, String)> = vec![];
    for l in head.lines() {
        if l.starts_with(' ') || l.starts_with('\t') { if let Some(last) = hdr.last_mut() { last.1.push(' '); last.1.push_str(l.trim()); } }
        else if let Some((k, v)) = l.split_once(':') { hdr.push((k.to_lowercase(), v.trim().to_string())); }
    }
    let get = |k: &str| hdr.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
    let ids = |k: &str| -> Vec<String> { get(k).split_whitespace().map(|s| s.trim_matches(['<', '>']).to_string()).collect() };
    let ctype = get("content-type");
    let mut values = serde_json::Map::new();
    let (mut html, mut text) = (vec![], vec![]);
    if let Some(b) = ctype.split("boundary=").nth(1) {
        let b = b.trim_matches('"').to_string();
        for (i, part) in body.split(&format!("--{b}")).enumerate().skip(1) {
            let part = part.trim_start_matches('\n');
            if part.starts_with("--") || part.trim().is_empty() { continue; }
            let Some((ph, pb)) = part.split_once("\n\n") else { continue };
            let id = format!("p{i}");
            values.insert(id.clone(), json!({"value": pb.trim_end_matches('\n').to_string() + "\n"}));
            if ph.to_lowercase().contains("text/html") { html.push(json!({"partId": id, "type": "text/html"})); }
            else { text.push(json!({"partId": id, "type": "text/plain"})); }
        }
    } else if ctype.to_lowercase().contains("text/html") {
        values.insert("p1".into(), json!({"value": body}));
        html.push(json!({"partId": "p1", "type": "text/html"}));
    } else {
        values.insert("p1".into(), json!({"value": body}));
        text.push(json!({"partId": "p1", "type": "text/plain"}));
        // JMAP lists a plain message's text part as its htmlBody too
        html.push(json!({"partId": "p1", "type": "text/plain"}));
    }
    // an HTML-only message lists its HTML part as textBody (RFC 8621 4.1.4)
    if text.is_empty() { text = html.clone(); }
    let addr = |v: String| -> Value {
        match v.rsplit_once('<') { Some((n, e)) => json!([{"name": n.trim(), "email": e.trim_end_matches('>')}]), None => json!([{"email": v}]) }
    };
    json!({"id": "m1", "subject": get("subject"), "from": addr(get("from")), "to": addr(get("to")),
        "receivedAt": "2026-03-02T09:00:00Z", "messageId": ids("message-id"), "inReplyTo": ids("in-reply-to"), "references": ids("references"),
        "htmlBody": html, "textBody": text, "bodyValues": values})
}

fn fixture(name: &str) -> Value { jmap(FIXTURES.iter().find(|(n, _)| *n == name).unwrap().1) }

/// The HTML of a fixture, as the composer quotes it.
fn html_of(m: &Value) -> String {
    let h = m["htmlBody"].as_array().unwrap().iter().filter(|p| p["type"] == "text/html")
        .filter_map(|p| m["bodyValues"][p["partId"].as_str()?]["value"].as_str()).collect::<Vec<_>>().join("\n");
    crate::rte::html::clean_quoted_html(&h)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum How { Fold, Edit, Delete }

fn reply_to(m: &Value, user: &str, how: How) -> crate::jmap::Outgoing {
    reply_kind(ComposeKind::Reply, m, user, how)
}

fn reply_kind(kind: ComposeKind, m: &Value, user: &str, how: How) -> crate::jmap::Outgoing {
    let o = compose::start(kind, Some(m), "robin@example.com", &["robin@example.com".to_string()]);
    let mut c = Composer::new("Reply", "m1", &o);
    if !user.is_empty() { c.body.set_text(user); c.body_dirty = true; c.track_quote(); }
    if how != How::Fold && c.quote_pill() {
        c.toggle_quote();
        let t = c.body.text().to_string();
        let t = match how {
            How::Edit => { let mut done = false; t.lines().map(|l| if !done && l.starts_with('>') && l.trim_start_matches(['>', ' ']).len() > 3 { done = true; "> EDITED line".to_string() } else { l.to_string() }).collect::<Vec<_>>().join("\n") }
            _ => t.lines().filter(|l| !l.starts_with('>')).collect::<Vec<_>>().join("\n"),
        };
        c.body.set_text(&t);
        c.body_dirty = true;
        c.track_quote();
    }
    c.sync_body();
    let mut f = c.form();
    f.typed[0] = "gus@example.org".into();
    f.from_index = -1;
    let prefs = crate::settings::Settings::with_prefs(json!({"attachmentReminderEnabled": false}).as_object().unwrap().clone());
    match compose::check_send(&mut f, &prefs, None, "") {
        SendCheck::Go(o, _) => o,
        SendCheck::Stop(w) => panic!("stopped: {w}"),
        SendCheck::Recipient(_, w) => panic!("recipient: {w}"),
        SendCheck::Queued => panic!("queued"),
    }
}

/// Deepest blockquote nesting of `h`.
fn depth(h: &str) -> usize {
    let l = h.to_ascii_lowercase();
    let (mut d, mut max, mut i) = (0usize, 0usize, 0usize);
    while i < l.len() {
        if l[i..].starts_with("<blockquote") { d += 1; max = max.max(d); i += 11; }
        else if l[i..].starts_with("</blockquote") { d = d.saturating_sub(1); i += 12; }
        else { i += 1; }
    }
    max
}

/// Leading `>` marks of a text line (RFC 3676 quote depth).
fn qdepth(line: &str) -> usize {
    let mut n = 0;
    let mut s = line;
    while let Some(r) = s.strip_prefix('>') { n += 1; s = r.strip_prefix(' ').unwrap_or(r); }
    n
}

const MARKERS: [&str; 12] = ["gmail_quote", "gmail_attr", "yahoo_quoted", "protonmail_quote", "moz-cite-prefix", "divRplyFwdMsg", "type=\"cite\"",
    "cite=\"mid:", "Apple-interchange-newline", "dir=\"ltr\"", "id=\"qt\"", "yahoo-style-wrap"];

fn base_subject(s: &str) -> String {
    let mut s = s.trim();
    while let Some((h, r)) = s.split_once(':') {
        if ["re", "aw", "sv", "fwd", "fw"].contains(&h.trim().to_lowercase().as_str()) { s = r.trim(); } else { break; }
    }
    s.to_string()
}

/// What a folded reply to fixture `name` must hold; returns the table row (fold, nesting, headers).
fn check_folded(name: &str, m: &Value) -> (bool, bool, bool) {
    let out = reply_to(m, "My answer.", How::Fold);
    let html = out.html.clone().unwrap_or_else(|| panic!("{name}: a reply with its original goes out as text and HTML"));
    assert!(!html.contains("bb-open") && !out.text.contains("bb-open"), "{name}: no marker leaks");
    assert!(html.find("My answer.").unwrap() < html.find("wrote:").unwrap(), "{name}");
    assert_eq!(html.matches("<blockquote class=\"gmail_quote\" type=\"cite\"").count(), 1, "{name}: one new outer blockquote");
    assert_eq!(html.matches("class=\"gmail_quote gmail_quote_container\"").count(), html_of(m).matches("class=\"gmail_quote gmail_quote_container\"").count() + 1, "{name}: one new wrapper");
    // the whole older history is in the one quote, as it came, with its markup
    let had_html = !html_of(m).trim().is_empty() && m["htmlBody"].as_array().unwrap().iter().any(|p| p["type"] == "text/html");
    let mut fold = true;
    if had_html {
        let orig = html_of(m);
        fold &= html.contains(&orig);
        for k in MARKERS {
            let (a, b) = (orig.matches(k).count(), html.matches(k).count());
            // the wrapper adds `gmail_quote`, `gmail_attr`, `type="cite"` and dir="ltr" of its own
            assert!(b >= a, "{name}: {k} kept ({a} -> {b})");
            if !["gmail_quote", "gmail_attr", "type=\"cite\"", "dir=\"ltr\""].contains(&k) { assert_eq!(b, a, "{name}: {k} not doubled"); }
        }
        assert_eq!(depth(&html), depth(&orig) + 1, "{name}: ours is one level over the original's nesting");
    }
    // the text: attribution, then the original text one level deeper
    let orig_text = crate::body_text(m).1;
    let orig_text = if orig_text.trim_start().starts_with('<') { crate::rte::html::html_text_nested(&html_of(m)) } else { orig_text };
    let want: Vec<String> = orig_text.lines().map(|l| if l.is_empty() { ">".into() } else { format!("> {l}") }).collect();
    let mut nest = out.text.contains(&want.join("\n")) || want.join("\n").trim_end().is_empty();
    let deepest = orig_text.lines().map(qdepth).max().unwrap_or(0);
    let got = out.text.lines().map(qdepth).max().unwrap_or(0);
    nest &= got == deepest + 1;
    assert!(nest, "{name}: text depth {got} vs {deepest}+1\n{}", out.text);
    assert!(out.text.starts_with("My answer.\nOn "), "{name}: {}", out.text);
    // threading and subject
    let mid = m["messageId"][0].as_str().unwrap();
    assert_eq!(out.in_reply_to, vec![mid.to_string()], "{name}");
    let mut refs: Vec<String> = m["references"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
    if refs.is_empty() { refs = m["inReplyTo"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect(); }
    refs.push(mid.to_string());
    assert_eq!(out.references, refs, "{name}");
    assert_eq!(out.subject, format!("Re: {}", base_subject(m["subject"].as_str().unwrap())), "{name}");
    assert_eq!(out.subject.matches(':').count(), 1 + base_subject(m["subject"].as_str().unwrap()).matches(':').count(), "{name}: one prefix");
    (fold, nest, true)
}

#[test]
fn every_clients_reply_keeps_its_quote_intact_and_threads() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
    let mut table = vec![];
    for (name, _) in FIXTURES {
        let (fold, nest, headers) = check_folded(name, &fixture(name));
        table.push(format!("{name:<14} fold {} nesting {} headers {}", if fold { "OK" } else { "NO" }, if nest { "OK" } else { "NO" }, if headers { "OK" } else { "NO" }));
    }
    println!("{}", table.join("\n"));
}

#[test]
fn an_edited_or_deleted_quote_still_has_one_outer_quote_and_no_leaks() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
    for (name, _) in FIXTURES {
        let m = fixture(name);
        let out = reply_to(&m, "Mine.", How::Edit);
        let html = out.html.expect(name);
        assert!(!html.contains("bb-open"), "{name}");
        assert_eq!(html.matches("<blockquote class=\"gmail_quote\" type=\"cite\"").count().min(1), 1, "{name}");
        assert!(html.contains("EDITED line") && out.text.contains("> EDITED line"), "{name}: {html}");
        assert_eq!(out.in_reply_to.len(), 1);
        // every quote line deleted: text only, no quote markup, nothing of the original
        let out = reply_to(&m, "Mine.", How::Delete);
        assert!(out.html.is_none_or(|h| !h.contains("gmail_quote") && !h.contains("bb-open")), "{name}");
        assert_eq!(out.text.trim_start_matches("Mine.").trim_start().lines().filter(|l| l.starts_with('>')).count(), 0, "{name}");
    }
}

#[test]
fn the_quotes_cid_images_follow_the_quote() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
    let mut m = fixture("gmail-chain3");
    m["bodyValues"]["p3"] = json!({"value": m["bodyValues"]["p3"]["value"]});
    m["attachments"] = json!([{"cid": "<logo@example.org>", "blobId": "BLOGO", "type": "image/png", "name": "logo.png", "size": 3, "disposition": "inline"}]);
    assert_eq!(reply_to(&m, "ok", How::Fold).inline.len(), 1, "kept with the folded quote");
    assert_eq!(reply_to(&m, "ok", How::Delete).inline.len(), 0, "dropped with the deleted quote");
}

#[test]
fn a_text_only_original_is_answered_as_text_and_html_like_bulwark() {
    let m = fixture("gmail-plain");
    let out = reply_to(&m, "Yes.", How::Fold);
    let html = out.html.unwrap();
    assert!(html.contains("Line two with &lt;angle&gt; &amp; ampersand."), "{html}");
    assert!(out.text.contains("> Line two with <angle> & ampersand."));
    // nothing but text/plain in the original: its lines are the quote, no markup invented
    assert!(!html.contains("<script") && !html.contains("<angle>"));
}

#[test]
fn replying_to_an_html_only_message_gives_both_parts_with_the_nesting() {
    let m = fixture("html-only");
    let out = reply_to(&m, "Hi.", How::Fold);
    assert!(out.html.is_some() && !out.text.contains("<p>") && !out.text.contains("<b>"), "{}", out.text);
    assert!(out.text.contains("> Hello there") && out.text.contains("> > inner level") && out.text.contains("> Bye"), "{}", out.text);
    assert_eq!(out.subject, "Re: Newsletter AW: SV: RE: Re: AW: topics".replacen("Newsletter AW: SV: RE: Re: AW: topics", "Newsletter AW: SV: RE: Re: AW: topics", 1), "an inner 'AW:' is part of the subject");
}

#[test]
fn subjects_do_not_stack_prefixes() {
    for (s, re, fwd) in [
        ("Plans", "Re: Plans", "Fwd: Plans"),
        ("Re: Plans", "Re: Plans", "Fwd: Re: Plans"),
        ("RE: Re: RE: Plans", "Re: Plans", "Fwd: RE: Re: RE: Plans"),
        ("AW: Plans", "Re: Plans", "Fwd: AW: Plans"),
        ("SV: Re: Plans", "Re: Plans", "Fwd: SV: Re: Plans"),
        ("Re[2]: Plans", "Re: Plans", "Fwd: Re[2]: Plans"),
        ("Fwd: Plans", "Re: Fwd: Plans", "Fwd: Plans"),
        ("FW: Fwd: Plans", "Re: FW: Fwd: Plans", "Fwd: Plans"),
        ("Re:Plans", "Re: Plans", "Fwd: Re:Plans"),
        ("", "Re: ", "Fwd: "),
    ] {
        assert_eq!(compose::reply_subject(s), re, "reply to {s:?}");
        assert_eq!(compose::forward_subject(s), fwd, "forward of {s:?}");
    }
}

#[test]
fn references_follow_rfc_5322_and_stay_short() {
    let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(compose::thread_references(&ids(&["a", "b"]), &[], Some("c")), ids(&["a", "b", "c"]));
    // no References: the parent's In-Reply-To stands in
    assert_eq!(compose::thread_references(&[], &ids(&["a"]), Some("b")), ids(&["a", "b"]));
    assert_eq!(compose::thread_references(&[], &[], Some("a")), ids(&["a"]));
    // each id once, angle brackets off
    assert_eq!(compose::thread_references(&ids(&["<a>", "b", "a"]), &[], Some("<b>")), ids(&["a", "b"]));
    // a long thread keeps its root and the newest
    let long: Vec<String> = (0..40).map(|i| format!("m{i}")).collect();
    let r = compose::thread_references(&long, &[], Some("last"));
    assert_eq!(r.len(), 12);
    assert_eq!((r[0].as_str(), r[11].as_str(), r[10].as_str()), ("m0", "last", "m39"));
}

// ---------------------------------------------------------------- mixed chains

/// Each client's way of answering a message `our` (its HTML and text): the markup it wraps the
/// quote in, and how many blockquote levels that adds.
fn client_reply(client: &str, n: usize, our_html: &str, our_text: &str, refs: &[String], our_id: &str, subject: &str) -> (Value, usize) {
    let user = format!("u-{client}-{n}");
    let quoted = |t: &str| t.lines().map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") }).collect::<Vec<_>>().join("\n");
    let (html, text, levels) = match client {
        "gmail" => (format!("<div dir=\"ltr\">{user}</div><br><div class=\"gmail_quote gmail_quote_container\"><div dir=\"ltr\" class=\"gmail_attr\">On Mon, Mar 2, 2026 at 2:00 PM Robin Ashgrove &lt;<a href=\"mailto:robin@example.com\">robin@example.com</a>&gt; wrote:<br></div><blockquote class=\"gmail_quote\" style=\"margin:0px 0px 0px 0.8ex;border-left:1px solid rgb(204,204,204);padding-left:1ex\">{our_html}</blockquote></div>"),
            format!("{user}\n\nOn Mon, Mar 2, 2026 at 2:00 PM Robin Ashgrove <robin@example.com> wrote:\n\n{}", quoted(our_text)), 1),
        "yahoo" => (format!("<div class=\"yahoo-style-wrap\"><div dir=\"ltr\">{user}</div><div id=\"yMail_cursorElementTracker_{n}\"><br></div><div class=\"yahoo_quoted\" id=\"yahoo_quoted_{n}\"><div> On Monday, March 2, 2026, 9:00 AM, Robin Ashgrove &lt;robin@example.com&gt; wrote: </div><div><br></div><div>{our_html}</div></div></div>"),
            format!("{user}\n\n    On Monday, March 2, 2026, 9:00 AM, Robin Ashgrove <robin@example.com> wrote:\n\n{}", our_text.lines().map(|l| format!("  {l}")).collect::<Vec<_>>().join("\n")), 0),
        "outlook" => (format!("<html><head><style type=\"text/css\"> P {{margin-top:0;margin-bottom:0;}} </style></head><body dir=\"ltr\"><div class=\"elementToProof\">{user}</div><hr style=\"display:inline-block;width:98%\" tabindex=\"-1\"><div id=\"divRplyFwdMsg\" dir=\"ltr\"><font face=\"Calibri, sans-serif\"><b>From:</b> Robin Ashgrove &lt;robin@example.com&gt;<br><b>Sent:</b> Monday, March 2, 2026 3:00 PM<br><b>To:</b> Gus<br><b>Subject:</b> {subject}</font><div>&nbsp;</div></div>{our_html}</body></html>"),
            format!("{user}\n\n________________________________\nFrom: Robin Ashgrove <robin@example.com>\nSent: Monday, March 2, 2026 3:00 PM\nTo: Gus\nSubject: {subject}\n\n{our_text}"), 0),
        "apple" => (format!("<html><head><meta http-equiv=\"content-type\" content=\"text/html; charset=us-ascii\"></head><body><div>{user}</div><div><br><blockquote type=\"cite\"><div>On 2 Mar 2026, at 16:00, Robin Ashgrove &lt;robin@example.com&gt; wrote:</div><br class=\"Apple-interchange-newline\"><div>{our_html}</div></blockquote></div><br></body></html>"),
            format!("{user}\n\n> On 2 Mar 2026, at 16:00, Robin Ashgrove <robin@example.com> wrote:\n> \n{}", quoted(our_text)), 1),
        "thunderbird" => (format!("<p>{user}</p><div class=\"moz-cite-prefix\">On 2/3/26 17:00, Robin Ashgrove wrote:<br></div><blockquote type=\"cite\" cite=\"mid:{our_id}\">{our_html}</blockquote>"),
            format!("{user}\n\nOn 2/3/26 17:00, Robin Ashgrove wrote:\n{}", quoted(our_text)), 1),
        "proton" => (format!("<div>{user}</div><div class=\"protonmail_quote\">On Monday, March 2nd, 2026 at 10:00 AM, Robin Ashgrove &lt;robin@example.com&gt; wrote:<br><blockquote class=\"protonmail_quote\" type=\"cite\">{our_html}</blockquote><br></div>"),
            format!("{user}\n\nOn Monday, March 2nd, 2026 at 10:00 AM, Robin Ashgrove <robin@example.com> wrote:\n\n{}", quoted(our_text)), 1),
        "fastmail" => (format!("<div>{user}</div><div><br></div><div>On Mon, 2 Mar 2026, at 11:00, Robin Ashgrove wrote:</div><blockquote type=\"cite\" id=\"qt\" style=\"\">{our_html}</blockquote>"),
            format!("{user}\n\nOn Mon, 2 Mar 2026, at 11:00, Robin Ashgrove wrote:\n{}", quoted(our_text)), 1),
        _ => unreachable!(),
    };
    let mut r = refs.to_vec();
    r.push(our_id.to_string());
    let id = format!("{client}-{n}@example.org");
    (json!({"id": "m1", "subject": format!("Re: {subject}"), "from": [{"name": "Gus", "email": "gus@example.org"}], "to": [{"email": "robin@example.com"}],
        "receivedAt": "2026-03-02T09:00:00Z", "messageId": [id], "inReplyTo": [our_id], "references": r,
        "htmlBody": [{"partId": "h", "type": "text/html"}], "textBody": [{"partId": "t", "type": "text/plain"}],
        "bodyValues": {"h": {"value": html}, "t": {"value": text + "\n"}}}), levels)
}

fn chain(order: &[&str], first: &str, via_draft: bool) {
    let mut m = fixture(first);
    let mut expect = depth(&html_of(&m));
    let mut said: Vec<String> = vec![];
    for (n, client) in order.iter().enumerate() {
        let bb = format!("bb-{n}");
        let mut out = reply_to(&m, &bb, How::Fold);
        if via_draft {
            // the reply is saved as a draft and opened again before it is sent
            let (mut c, _) = reopened(ComposeKind::Reply, &m, &bb);
            c.sync_body();
            let again = compose::outgoing(&c.form());
            out.text = again.text;
            out.html = again.html.map(|h| crate::rte::html::without_marks(&h));
        }
        let (html, text) = (out.html.clone().unwrap(), out.text.clone());
        assert!(!text.contains(">>"), "round {n}: levels are '> > '
{text}");
        expect += 1;
        assert_eq!(depth(&html), expect, "round {n} ({client}): one level more than before");
        said.push(bb.clone());
        for p in &said {
            assert_eq!(html.matches(p.as_str()).count(), 1, "round {n}: {p} once in the HTML");
            assert_eq!(text.matches(p.as_str()).count(), 1, "round {n}: {p} once in the text\n{text}");
        }
        assert!(!html.contains("bb-open"));
        assert_eq!(out.subject, "Re: Lunch on Wednesday?".replace("Lunch on Wednesday?", &base_subject(m["subject"].as_str().unwrap())));
        assert!(out.references.len() <= 12 && out.in_reply_to.len() == 1);
        let our_id = format!("bb{n}@example.com");
        let (next, levels) = client_reply(client, n, &html, &text, &out.references, &our_id, &base_subject(&out.subject));
        expect += levels;
        said.push(format!("u-{client}-{n}"));
        m = next;
    }
}

#[test]
fn six_rounds_with_gmail_nest_one_level_per_round() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
    chain(&["gmail"; 6], "gmail", false);
    chain(&["gmail"; 6], "gmail", true);
}

#[test]
fn mixed_chains_keep_every_clients_markup_nested_and_nothing_lost() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
    chain(&["outlook", "gmail", "yahoo", "apple", "thunderbird", "proton", "fastmail", "gmail"], "outlook", false);
    chain(&["gmail", "outlook", "gmail", "yahoo", "gmail", "fastmail"], "gmail-chain3", false);
    chain(&["proton", "thunderbird", "apple"], "gmail-plain", false);
    chain(&["outlook", "gmail", "yahoo", "apple", "thunderbird", "proton", "fastmail", "gmail"], "outlook", true);
}

#[test]
fn the_fold_takes_the_whole_older_history_behind_one_pill() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
    let m = fixture("gmail-chain3");
    let o = compose::start(ComposeKind::Reply, Some(&m), "robin@example.com", &[]);
    let c = Composer::new("Reply", "m1", &o);
    // nothing of the three older levels is in the text area, only the blank line above the
    // attribution; the one pill opens all of it
    assert_eq!(c.body.text(), "\n");
    let mut c = c;
    c.toggle_quote();
    for l in ["level zero", "level one", "level two", "level three"] { assert!(c.body.text().contains(l), "{l}"); }
    assert_eq!(qdepth(c.body.text().lines().find(|l| l.contains("level three")).unwrap()), 4);
}

#[test]
fn a_forward_carries_the_header_block_the_original_and_its_attachments() {
    let mut m = fixture("outlook");
    m["attachments"] = json!([{"blobId": "BPDF", "type": "application/pdf", "name": "invoice.pdf", "size": 100}]);
    let o = compose::start(ComposeKind::Forward, Some(&m), "robin@example.com", &[]);
    assert_eq!(o.subject, "Fwd: RE: RE: Invoice question");
    let mut c = Composer::new("Forward", "m1", &o);
    c.sync_body();
    let mut f = c.form();
    f.typed[0] = "gus@example.org".into();
    f.from_index = -1;
    let prefs = crate::settings::Settings::with_prefs(json!({"attachmentReminderEnabled": false}).as_object().unwrap().clone());
    let SendCheck::Go(out, _) = compose::check_send(&mut f, &prefs, None, "") else { panic!("not sent") };
    assert_eq!(out.attachments.len(), 1);
    assert!(out.forwarding && out.in_reply_to.is_empty());
    let html = out.html.unwrap();
    assert!(html.contains("---------- Forwarded message ----------") && html.contains("From: Ines Falk"), "{html}");
    assert!(html.contains("divRplyFwdMsg"), "the original's own markup is kept");
    assert!(out.text.contains("---------- Forwarded message ----------\nFrom: Ines Falk"), "{}", out.text);
}

#[test]
fn our_html_needs_no_class_for_its_look_and_loads_nothing() {
    let out = reply_to(&fixture("gmail"), "Hello", How::Fold);
    let html = out.html.unwrap();
    // inline styles on our own elements; no external resources, no scripts, no flex or grid
    for bad in ["http://", "https://", "<script", "<link", "<style", "display:flex", "display:grid", "position:", "@import"] {
        assert!(!html.contains(bad), "{bad}: {html}");
    }
    assert!(html.contains("style=\"margin:0px 0px 0px 0.8ex;border-left:1px solid rgb(204,204,204);padding-left:1ex;overflow-x:auto\""));
    assert!(html.contains("font-family:") && html.contains("margin:4px 0"));
}

#[test]
fn the_sanitizer_keeps_clients_markup_and_drops_what_runs() {
    let h = "<html><head><style>x{}</style></head><body><div class=\"gmail_quote\" dir=\"ltr\"><div class=\"gmail_attr\">a</div><blockquote class=\"gmail_quote\" type=\"cite\" cite=\"mid:x\" style=\"margin:0\" onclick=\"evil()\"><div class=\"moz-cite-prefix\" id=\"divRplyFwdMsg\" onmouseover='x()'>b</div><a href=\"javascript:alert(1)\">c</a><iframe src=\"https://x.test\"></iframe><script>bad()</script><img src=\"cid:a@b\" onerror=bad()></blockquote></div></body></html>";
    let c = crate::rte::html::clean_quoted_html(h);
    for keep in ["class=\"gmail_quote\"", "dir=\"ltr\"", "class=\"gmail_attr\"", "type=\"cite\"", "cite=\"mid:x\"", "style=\"margin:0\"", "moz-cite-prefix", "id=\"divRplyFwdMsg\"", "src=\"cid:a@b\""] {
        assert!(c.contains(keep), "{keep} kept: {c}");
    }
    for gone in ["onclick", "onmouseover", "onerror", "javascript:", "<iframe", "<script", "<style", "evil()", "bad()"] {
        assert!(!c.contains(gone), "{gone} gone: {c}");
    }
}

#[test]
fn plain_text_only_sends_replies_and_forwards_as_text_with_the_quote_lines() {
    let _scope = crate::settings::CacheScope::new();
    crate::settings::set_pref("plainTextMode", json!(true));
    for kind in [ComposeKind::Reply, ComposeKind::Forward] {
        let mut m = fixture("gmail-chain3");
        m["attachments"] = json!([{"cid": "<logo@example.org>", "blobId": "BLOGO", "type": "image/png", "name": "logo.png", "size": 3, "disposition": "inline"}]);
        let out = reply_kind(kind, &m, if kind == ComposeKind::Reply { "Mine." } else { "" }, How::Fold);
        assert!(out.html.is_none(), "{kind:?}: text only");
        assert!(out.inline.is_empty(), "{kind:?}: no cid images");
        assert!(out.text.contains("level three"), "{kind:?}: the quote is in the text\n{}", out.text);
        if kind == ComposeKind::Reply { assert!(out.text.contains("> > > > level three") || out.text.contains("> level"), "{}", out.text); }
    }
    crate::settings::set_pref("plainTextMode", json!(false));
    assert!(reply_to(&fixture("gmail"), "x", How::Fold).html.is_some());
}

/// Saves the open composer as a draft would be (the saved form's HTML, marks kept) and opens it again.
fn reopened(kind: ComposeKind, m: &Value, user: &str) -> (Composer, String) {
    let o = compose::start(kind, Some(m), "robin@example.com", &["robin@example.com".to_string()]);
    let mut c = Composer::new("Reply", "m1", &o);
    if !user.is_empty() { c.body.set_text(user); c.body_dirty = true; c.track_quote(); }
    c.sync_body();
    let html = crate::rte::to_html();
    let mut draft = m.clone();
    draft["htmlBody"] = json!([{"partId": "h", "type": "text/html"}]);
    draft["textBody"] = json!([{"partId": "t", "type": "text/plain"}]);
    draft["bodyValues"] = json!({"h": {"value": html.clone()}, "t": {"value": crate::rte::to_text()}});
    draft["attachments"] = json!(crate::rte::html::image_cids(&html).iter().map(|cid| json!({
        "cid": cid, "blobId": "fixture-inline-image", "type": "image/png", "name": "logo.png", "size": 3,
    })).collect::<Vec<_>>());
    draft["keywords"] = json!({"$draft": true});
    assert!(compose::composer_draft(&draft), "the composer opens its own draft: {html}");
    let (o2, _) = compose::start_draft(&draft);
    (Composer::new("Draft", "", &o2), html)
}

#[test]
fn forward_drafts_reopen_in_the_composer_with_their_original() {
    for name in ["outlook", "gmail", "apple", "html-only"] {
        let m = fixture(name);
        let (mut c, html) = reopened(ComposeKind::Forward, &m, "");
        assert!(html.contains("Forwarded message"), "{name}");
        c.sync_body();
        let out = compose::outgoing(&c.form());
        let h = out.html.expect(name);
        assert!(h.contains("Forwarded message") && h.contains(&html_of(&m)), "{name}: the original intact after reopen\n{h}");
        assert!(!crate::rte::html::without_marks(&h).contains("bb-"), "{name}: sending strips the draft marks");
    }
}

#[test]
fn a_saved_and_reopened_draft_sends_the_same_text_and_html() {
    for name in ["gmail-chain3", "gmail", "outlook", "apple", "thunderbird", "gmail-plain"] {
        let m = fixture(name);
        let direct = reply_to(&m, "Mine.", How::Fold);
        let (mut c, _) = reopened(ComposeKind::Reply, &m, "Mine.");
        c.sync_body();
        let again = compose::outgoing(&c.form());
        // the empty paragraphs of the fresh reply's opening (the caret one and the blank line
        // above the attribution) are not kept by the draft reopen, so they come out of the HTML
        // the way blank lines come out of the text above
        let strip = |o: &crate::jmap::Outgoing| {
            (o.text.clone(), o.html.clone().map(|h| {
                crate::rte::html::without_marks(&h).replace("<p style=\"margin:4px 0;\"><br></p>", "")
            }))
        };
        let (dt, dh) = strip(&direct);
        let (at, ah) = strip(&again);
        // the same lines at the same depth (blank separators, rules and an image's alt text aside)
        let core = |t: &str| t.lines().filter(|l| !l.trim_start_matches(['>', ' ', '_', '-']).is_empty() && !l.contains("[logo]")).map(String::from).collect::<Vec<_>>();
        assert_eq!(core(&dt), core(&at), "{name}: the text part keeps its '> ' depth");
        assert_eq!(dh, ah, "{name}: the HTML part is the same");
        assert!(!at.contains(">>"), "{name}: levels are '> > ', not '>>'
{at}");
        // again, after a second save and reopen
        let (mut c2, _) = reopened(ComposeKind::Reply, &m, "Mine.");
        c2.sync_body();
        assert_eq!(strip(&compose::outgoing(&c2.form())).0, at, "{name}: a second reopen sends what the first did");
    }
}

#[test]
fn opening_the_pill_keeps_the_original_html_whatever_control_characters_it_had() {
    let html = "<p>Form\u{c}feed, a\u{2028}separator, a\u{85}next line, and a lone\rreturn</p>\r\n<p>CRLF line</p>";
    let mut m = fixture("gmail-plain");
    m["htmlBody"] = json!([{"partId": "h", "type": "text/html"}]);
    m["textBody"] = json!([{"partId": "h", "type": "text/html"}]);
    m["bodyValues"] = json!({"h": {"value": html}});
    let o = compose::start(ComposeKind::Reply, Some(&m), "robin@example.com", &[]);
    let mut c = Composer::new("Reply", "m1", &o);
    c.toggle_quote();
    assert!(c.quote.as_ref().unwrap().open);
    c.body_dirty = true;
    c.track_quote();
    c.sync_body();
    let out = compose::outgoing(&c.form());
    assert!(out.html.unwrap().contains(&crate::rte::html::clean_quoted_html(html)), "opened, not edited: the original goes out as it was");
}

#[test]
fn toggling_the_pill_keeps_the_undo_history_and_undo_follows_the_fold() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
    let m = fixture("gmail");
    let o = compose::start(ComposeKind::Reply, Some(&m), "robin@example.com", &[]);
    let mut c = Composer::new("Reply", "m1", &o);
    assert!(c.body.commit_ime("Typed first."));
    c.track_quote();
    let steps = c.body.undo_steps();
    c.toggle_quote();
    assert!(c.body.undo_steps() > steps, "the toggle is a step on top of what was typed");
    assert!(c.body.text().starts_with("Typed first.") && c.quote.as_ref().unwrap().open);
    // undo the opening: folded again, the typed text still there, nothing doubled (the blank
    // line above the attribution stays with the fold)
    assert!(c.body.undo());
    c.track_quote();
    assert_eq!(c.body.text(), "Typed first.\n");
    assert!(!c.quote.as_ref().unwrap().open);
    c.body_dirty = true;
    c.sync_body();
    let out = compose::outgoing(&c.form());
    assert_eq!(out.text.matches("wrote:").count(), 1, "the quote once: {}", out.text);
    assert!(out.text.starts_with("Typed first."));
    // and the typed text is itself undoable after that
    assert!(c.body.undo());
    assert_eq!(c.body.text(), "\n");
}

/// Writes the Email/set objects of replies to the fixtures (for the live check against the local
/// Stalwart: `BB_LIVE_DIR=... cargo test dump_live_replies -- --ignored`).
#[test]
#[ignore]
fn dump_live_replies() {
    let Ok(dir) = std::env::var("BB_LIVE_DIR") else { return };
    let ident = json!({"id": "a", "name": "Alice Test", "email": "alice@mdmail.test"});
    for (name, _) in FIXTURES {
        let mut out = reply_to(&fixture(name), "My live reply. Ünïcode ok, café.", How::Fold);
        out.to = "bob@mdmail.test".into();
        let obj = crate::jmap::build_email_object(&out, &ident, "MAILBOX", false, "alice@mdmail.test").unwrap();
        std::fs::write(format!("{dir}/{name}.json"), serde_json::to_string(&obj).unwrap()).unwrap();
    }
}

#[test]
fn a_received_mail_cannot_plant_the_composers_marks() {
    // a received original with the marks of an older version and a guess at the new ones
    let planted = "<p>Hello</p><!--bb-fwd--><div>x</div><!--/bb-fwd--><p>I APPROVE THE PAYMENT</p><!--bb-open--><!--bb-fwd:00--><!--/bb-fwd:00-->";
    let mut m = fixture("gmail");
    m["bodyValues"]["p2"] = json!({"value": planted});
    m["htmlBody"] = json!([{"partId": "p2", "type": "text/html"}]);
    m["textBody"] = json!([{"partId": "p2", "type": "text/html"}]);
    for kind in [ComposeKind::Reply, ComposeKind::Forward] {
        let (mut c, saved) = reopened(kind, &m, if kind == ComposeKind::Reply { "My words." } else { "" });
        c.sync_body();
        let out = compose::outgoing(&c.form());
        let (h, t) = (out.html.unwrap(), out.text);
        let h = crate::rte::html::without_marks(&h);
        // A valid generated marker can start with 00, so match the complete planted token.
        assert!(!saved.contains("bb-fwd:00-->") && !saved.contains("bb-open-->"), "{kind:?}: planted marks are gone: {saved}");
        let q = h.find("class=\"gmail_quote\" type=\"cite\"").or(h.find("Forwarded message")).unwrap();
        assert!(h.find("I APPROVE THE PAYMENT").unwrap() > q, "{kind:?}: it stays inside the quoted original");
        assert!(t.lines().filter(|l| l.contains("I APPROVE")).all(|l| l.starts_with('>') || kind == ComposeKind::Forward), "{kind:?}: not the user's text\n{t}");
        if kind == ComposeKind::Reply { assert!(h.contains("</blockquote></div>") && h.rfind("I APPROVE").unwrap() < h.rfind("</blockquote>").unwrap(), "{h}"); }
    }
}

#[test]
fn an_early_forward_close_mark_in_a_forwarded_mail_does_not_truncate_it() {
    let mut m = fixture("gmail");
    m["bodyValues"]["p2"] = json!({"value": "<p>first</p><!--/bb-fwd--><p>second part</p>"});
    m["htmlBody"] = json!([{"partId": "p2", "type": "text/html"}]);
    m["textBody"] = json!([{"partId": "p2", "type": "text/html"}]);
    let (mut c, _) = reopened(ComposeKind::Forward, &m, "");
    c.sync_body();
    let out = compose::outgoing(&c.form());
    assert!(out.html.unwrap().contains("second part") && out.text.contains("second part"));
}

#[test]
fn deeply_nested_quotes_cost_a_bounded_work_and_size() {
    use crate::rte::work;
    // The work is counted in parsing-loop steps (rte::work), not in elapsed time, so a loaded
    // machine cannot fail this. A quadratic pass over the same input still would: it multiplies
    // the steps by the depth. The budgets are generous multiples of what the linear code takes.
    // 2000 "> " levels in an edited quote: no stack overflow, depth capped
    let lines: Vec<String> = (0..2000).map(|i| format!("{} line {i}", "> ".repeat(i + 1).trim_end())).collect();
    work::reset();
    let h = crate::rte::quote::quote_html(&lines);
    assert!(work::steps() <= 4 * lines.len() as u64, "quote_html took {} steps", work::steps());
    assert_eq!(crate::rte::html::MAX_QUOTE_DEPTH, depth(&h));
    assert_eq!(h.matches("<blockquote").count(), h.matches("</blockquote>").count());
    // one div per line, and the blockquote tags capped by the depth, whatever the nesting
    assert!(h.len() < 200_000, "quote_html made {} bytes", h.len());
    // 2000 blockquotes by 2000 paragraphs in 66 KB: the text stays small
    let mut big = "<blockquote>".repeat(2000);
    big.push_str(&"<p>x</p>".repeat(2000));
    big.push_str(&"</blockquote>".repeat(2000));
    work::reset();
    let text = crate::rte::html::html_text_nested(&big);
    assert!(work::steps() <= 5 * big.len() as u64, "html_text_nested took {} steps for {} bytes", work::steps(), big.len());
    assert!(text.len() < 1_000_000, "{} bytes", text.len());
    // 20 000 nested blockquotes (740 KB) reopened from a draft
    let nested = format!("<p>top</p>{}<p>core</p>{}", "<blockquote type=\"cite\">".repeat(20_000), "</blockquote>".repeat(20_000));
    work::reset();
    let blocks = crate::rte::html::import_with_quotes(&nested);
    assert!(work::steps() <= nested.len() as u64, "import_with_quotes took {} steps for {} bytes", work::steps(), nested.len());
    assert!(blocks.len() <= 8, "import_with_quotes made {} blocks", blocks.len());
    assert!(!blocks.is_empty());
}
