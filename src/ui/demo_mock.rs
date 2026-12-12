//! The mockup data set of the demo (`MDMAIL_DEMO=mockups`): the messages, folders and tags the
//! mockups in `docs/mockups/` show (mail-3pane, mail-densities, mail-multiselect, mail-tag), so a
//! screen can be put next to its mockup. The old demo (`MDMAIL_DEMO=1`) is untouched. Everything
//! is made up (example.com / example.org / example.net) and built in: no picture or file comes
//! from the network.
use serde_json::{json, Value};

/// One file: (name, type, size).
type File = (&'static str, &'static str, u64);

/// One list row of the mockup.
pub struct Row {
    pub name: &'static str,
    pub email: &'static str,
    pub subject: &'static str,
    pub preview: &'static str,
    /// Local time of day.
    pub at: (u32, u32),
    /// Days before today.
    pub days: i64,
    pub unread: bool,
    pub star: bool,
    pub files: &'static [File],
    /// The conversation's size (the count pill).
    pub thread: usize,
    pub tags: &'static [&'static str],
}

const PDF: &str = "application/pdf";
const XLS: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const JPG: &str = "image/jpeg";

const fn row(name: &'static str, email: &'static str, subject: &'static str, preview: &'static str, at: (u32, u32), days: i64,
    unread: bool, star: bool, files: &'static [File], thread: usize, tags: &'static [&'static str]) -> Row {
    Row { name, email, subject, preview, at, days, unread, star, files, thread, tags }
}

pub const ROWS: [Row; 12] = [
    row("Ada Fernwood", "ada.fernwood@example.com", "Q3 planning: draft agenda for Thursday",
        "Here is the draft agenda. I moved the budget review to the start so we can finish by 11.", (10, 42), 0, true, true,
        &[("Q3-agenda-draft.pdf", PDF, 182_000), ("Budget-2026.xlsx", XLS, 64_000), ("lake-house.jpg", JPG, 1_160_000)], 4, &["work"]),
    row("Delia Marsh", super::demo_senders::GRAVATAR, "Re: Venue for the team offsite",
        "The lake house has room for twelve and a kitchen. They hold the date until Friday.", (9, 15), 0, true, false, &[], 3, &[]),
    row("The Example Digest", "digest@news.example.net", "This week: twelve small tools worth a look",
        "A calendar that fits in a terminal, a font viewer and a tiny image tool.", (8, 1), 0, false, false, &[], 1, &["news"]),
    row("Example Billing", "billing@brand.example.test", "Your invoice for November is ready",
        "Invoice INV-20481 for 14.00 EUR is attached. No action is needed.", (7, 30), 0, false, false,
        &[("INV-20481.pdf", PDF, 41_000)], 1, &["receipts"]),
    row("Elio Brandt", "elio.brandt@example.com", "Photos from Saturday",
        "Uploaded the good ones. The one by the bridge came out better than I thought.", (18, 20), 1, false, true,
        &[("bridge.jpg", JPG, 1_160_000)], 1, &[]),
    row("Hana Ito", "hana.ito@example.org", "Contract review: two questions",
        "Clause 4.2 still says thirty days. Was that on purpose, or did the edit get lost?", (15, 5), 1, true, false, &[], 2, &["work", "urgent"]),
    row("Example Rail", "tickets@rail.example.net", "Your tickets: Wed 2 Dec, 07:48",
        "Coach 5, seat 41. Show this code at the gate. Changes are free until 06:00.", (12, 10), 2, false, false,
        &[("tickets.pdf", PDF, 88_000)], 1, &["travel"]),
    row("Gus Halloran", "gus.halloran@example.com", "Book club, December pick",
        "Three votes for the lighthouse one. If nobody objects by Sunday that's it.", (9, 40), 2, false, false, &[], 1, &[]),
    row("Lena Sorrel", "lena.sorrel@example.org", "Re: Server move checklist",
        "Done with steps 1 to 6. DNS is the last one, I'll do it tonight after ten.", (21, 3), 3, false, false, &[], 6, &[]),
    row("Ivo Petrak", "ivo.petrak@example.net", "Lunch on Wednesday?",
        "There's a new place by the station. They do soup and bread and not much else.", (11, 50), 4, false, false, &[], 1, &[]),
    row("Juno Ashby", "juno.ashby@example.com", "Slides for the workshop",
        "v3 attached. I cut the history part and kept the demo short.", (16, 25), 5, false, false,
        &[("workshop-v3.pdf", PDF, 920_000)], 1, &[]),
    row("Kit Morrow", "kit.morrow@example.net", "Your parcel is on its way",
        "Expected Thursday between 9 and 13. Track it with the link below.", (10, 5), 5, false, false, &[], 1, &[]),
];

/// The tags of the mockups' sidebar and picker: (id, label, colour).
pub const TAGS: [(&str, &str, &str); 6] = [
    ("work", "Work", "blue"), ("urgent", "Urgent", "red"), ("receipts", "Receipts", "green"),
    ("travel", "Travel", "purple"), ("news", "News", "teal"), ("family", "Family", "orange"),
];

/// The tags the mockup demo nests (the slides of "Show tags as a tree", Settings > Folders):
/// the same six with two under Work and one under Receipts, so the tree and its flat list can
/// both be probed. (id, label, colour)
pub const TAGS_NESTED: [(&str, &str, &str); 10] = [
    ("work", "Work", "blue"), ("work/clients", "Clients", "indigo"), ("work/budget", "Budget", "amber"),
    ("urgent", "Urgent", "red"), ("receipts", "Receipts", "green"), ("receipts/2026", "2026", "lime"),
    ("travel", "Travel", "purple"), ("news", "News", "teal"), ("family", "Family", "orange"),
    // a level with no tag of its own: the sidebar shows it as a heading over 2025
    ("archive/2025", "2025", "gray"),
];

/// The folders the mockups' sidebar shows: (key, name, parent, role, messages, unread).
pub const TREE: [(&str, &str, &str, &str, usize, usize); 11] = [
    ("inbox", "Inbox", "", "inbox", 12, 12),
    ("drafts", "Drafts", "", "drafts", 2, 2),
    ("sent", "Sent", "", "sent", 8, 0),
    ("archive", "Archive", "", "archive", 40, 0),
    ("junk", "Spam", "", "junk", 3, 3),
    ("trash", "Trash", "", "trash", 5, 0),
    ("projects", "Projects", "", "", 4, 4),
    ("q3", "Q3 report", "projects", "", 6, 0),
    ("offsite", "Offsite", "projects", "", 3, 1),
    ("receipts", "Receipts", "", "", 9, 0),
    ("travel", "Travel", "", "", 5, 0),
];

/// The received time of row `k`: its local time of day, `days` days before the local day of `now`
/// (never later than a minute before `now`, so a morning run still lists it as received).
fn received(now: i64, k: usize) -> chrono::DateTime<chrono::Utc> {
    use chrono::{Duration, Local, TimeZone};
    let r = &ROWS[k];
    let today = Local.timestamp_opt(now, 0).single().unwrap_or_else(Local::now).date_naive();
    let day = today - Duration::days(r.days);
    let at = day.and_hms_opt(r.at.0, r.at.1, 0).and_then(|t| Local.from_local_datetime(&t).earliest()).map(|t| t.timestamp()).unwrap_or(now - 3600);
    let at = at.min(now - 60 - k as i64 * 60);
    chrono::DateTime::from_timestamp(at, 0).unwrap_or_default()
}

fn stamp(t: chrono::DateTime<chrono::Utc>) -> String { t.format("%Y-%m-%dT%H:%M:%SZ").to_string() }

/// Inbox message `k` as Email/get returns it.
pub fn message(k: usize, mailbox: &str, now: i64) -> Value {
    let r = &ROWS[k];
    let at = stamp(received(now, k));
    let mut keywords = serde_json::Map::new();
    if !r.unread { keywords.insert("$seen".into(), json!(true)); }
    if r.star { keywords.insert("$flagged".into(), json!(true)); }
    for t in r.tags { keywords.insert(format!("$label:{t}"), json!(true)); }
    let files: Vec<Value> = r.files.iter().enumerate().map(|(i, (n, ty, size))| {
        let blob = if *ty == JPG { crate::ui::demo::DEMO_IMAGE_BLOB.to_string() } else { format!("demo-blob-{k}-{i}") };
        json!({"name": n, "type": ty, "size": size, "disposition": "attachment", "blobId": blob})
    }).collect();
    let mut m = json!({
        "id": format!("{mailbox}-m{k}"),
        "threadId": format!("{mailbox}-t{k}"),
        "mailboxIds": {mailbox: true},
        "keywords": keywords,
        "from": [{"name": r.name, "email": r.email}],
        "to": [{"name": "Robin Ashgrove", "email": "robin@example.com"}],
        "subject": r.subject, "preview": r.preview,
        "receivedAt": at, "sentAt": at,
        "size": 4_000 + files.iter().filter_map(|f| f["size"].as_u64()).sum::<u64>(),
        "hasAttachment": !files.is_empty(),
        "attachments": files,
    });
    if k == 3 {
        m["headers"] = json!([
            {"name": "X-Spam-Status", "value": "No, score=1.3 required=5.0"},
            {"name": "X-Spam-AI", "value": "transactional; p=0.90; confidence=0.88; model=demo; tier=1"},
            {"name": "Received", "value": "from mx.brand.example.test by mail.example.com with ESMTPS"},
            {"name": "Authentication-Results", "value": "mail.example.com; spf=pass smtp.mailfrom=brand.example.test; dkim=pass header.d=brand.example.test; dmarc=pass header.from=brand.example.test policy.dmarc=reject; iprev=pass policy.iprev=192.0.2.1"},
        ]);
        crate::auth::prepare_sender_row(&mut m, super::demo_senders::SERVER, &[], true);
    }
    if k == 0 && crate::ui::demo::mockup_banners() { m["from"][0]["email"] = json!("ada.fernwood@example.org"); }
    m
}

/// Each conversation's size in the list (the mockup's count pills).
pub fn thread_sizes(mailbox: &str) -> std::collections::HashMap<String, usize> {
    ROWS.iter().enumerate().map(|(k, r)| (format!("{mailbox}-t{k}"), r.thread)).collect()
}

/// The open message: the list row's values with its body. The first is the mockup's message with
/// its quote; the rest are short.
pub fn body(k: usize, mailbox: &str, now: i64) -> Value {
    let mut m = message(k, mailbox, now);
    let first = ROWS[k].name.split(' ').next().unwrap_or("").to_string();
    let text = if k == 0 {
        m["to"] = json!([{"name": "Robin Ashgrove", "email": "robin@example.com"}, {"name": "Basil Quarry", "email": "basil.quarry@example.com"}, {"name": "Delia Marsh", "email": "delia.marsh@example.org"}]);
        concat!(
            "Hi Robin,\n\n",
            "Here is the draft agenda for Thursday. I moved the budget review to the start so we can finish by 11, and left twenty minutes at the end for the offsite plans.\n\n",
            "1. Budget review (Basil)\n2. Hiring plan for Q1 (Delia)\n3. Server move: what is left (Lena)\n4. Offsite: venue and dates\n\n",
            "If anything is missing, add it to the file before Wednesday evening. The budget sheet is attached; the numbers in column F are still estimates.\n\n",
            "Thanks,\nAda\n\n",
            "On Tue 24 Nov, Robin Ashgrove wrote:\n> Could you send the agenda a day or two early this time?").to_string()
    } else if k == 8 {
        // the thread mockup's open message: two paragraphs, its quote folded behind the pill
        concat!(
            "Done with steps 1 to 6. Mail is flowing through the new server and the old one only relays.

",
            "DNS is the last one. I'll switch it tonight after ten, when nobody is sending. The TTL is already down to five minutes, so it should settle by midnight.

",
            "On Fri 27 Nov, Corin Vale wrote:
> Backups are verified, restore took 14 minutes on the test box.").to_string()
    } else {
        format!("Hi Robin,\n\n{}\n\nThanks,\n{first}", ROWS[k].preview)
    };
    m["textBody"] = json!([{"partId": "1", "type": "text/plain"}]);
    m["htmlBody"] = json!([{"partId": "1", "type": "text/plain"}]);
    m["bodyValues"] = json!({"1": {"value": text}});
    if k == 0 && crate::ui::demo::mockup_banners() { banners(&mut m, &text); }
    if k == 2 && crate::ui::demo::mockup_html() { digest_html(&mut m); }
    // the digest is a mailing-list message: its header row shows the quiet Unsubscribe link
    if k == 2 {
        m["headers"] = json!([{"name": "List-Unsubscribe", "value": "<https://news.example.net/unsub?u=42>"}, {"name": "List-Unsubscribe-Post", "value": "List-Unsubscribe=One-Click"}]);
    }
    m
}

/// The rest of the "Server move checklist" conversation (row 8, six messages): the mockup's
/// thread shows the first, "3 more messages" and the one before the open message. They are not
/// in the list, so they have no body (the demo opens none of them).
pub fn thread_extra(thread_id: &str, now: i64) -> Vec<Value> {
    let Some((mailbox, k)) = thread_id.rsplit_once("-t") else { return Vec::new() };
    let Some(k) = k.parse::<usize>().ok().filter(|&k| k < ROWS.len()) else { return Vec::new() };
    if k != 8 {
        return (0..ROWS[k].thread.saturating_sub(1)).map(|i| {
            let mut m = message(k, mailbox, now);
            let own = i % 2 == 1;
            let at = stamp(received(now, k) - chrono::Duration::days(3) - chrono::Duration::hours((10 - i) as i64));
            m["id"] = json!(format!("{mailbox}-m{}", 200 + k * 10 + i));
            m["receivedAt"] = json!(at);
            m["sentAt"] = json!(at);
            m["keywords"] = json!({"$seen": true});
            m["hasAttachment"] = json!(false);
            m["attachments"] = json!([]);
            if own { m["from"] = json!([{"name": "Robin Ashgrove", "email": "robin@example.com"}]); }
            m["preview"] = json!(if own { "Thanks, I'll take a look." } else { "Here are my notes from our last discussion." });
            m
        }).collect();
    }
    let base = received(now, 8);
    let rows: [(&str, &str, &str, i64); 5] = [
        ("Lena Sorrel", "lena.sorrel@example.org", "Here is the list for the move. Steps 1 to 3 are on me, 4 and 5 need the old box.", 90),
        ("Corin Vale", "corin.vale@example.net", "Which box do we start with?", 80),
        ("Lena Sorrel", "lena.sorrel@example.org", "The old one, it has the mail spool.", 70),
        ("Corin Vale", "corin.vale@example.net", "Steps 4 and 5 are done.", 60),
        ("Corin Vale", "corin.vale@example.net", "Backups are verified, restore took 14 minutes on the test box.", 30),
    ];
    rows.iter().enumerate().map(|(i, (name, email, preview, hours))| {
        let at = stamp(base - chrono::Duration::hours(*hours));
        json!({
            "id": format!("{mailbox}-m{}", 100 + i), "threadId": thread_id, "mailboxIds": {mailbox: true},
            "keywords": {"$seen": true}, "from": [{"name": name, "email": email}],
            "to": [{"name": "Robin Ashgrove", "email": "robin@example.com"}],
            "subject": "Re: Server move checklist", "preview": preview, "receivedAt": at, "sentAt": at,
            "size": 4_000, "hasAttachment": false, "attachments": [],
        })
    }).collect()
}

pub fn replies(mailbox: &str, now: i64) -> impl Iterator<Item = Value> + '_ {
    (0..ROWS.len()).flat_map(move |i| thread_extra(&format!("{mailbox}-t{i}"), now))
}

/// The body of one of [`thread_extra`]'s messages (a card of the thread mockup expanded): its list
/// values with a short text; the one just before the open message is a small HTML page, so a card
/// shows a page of its own.
pub fn thread_body(id: &str, now: i64) -> Option<Value> {
    let (mailbox, k) = id.rsplit_once("-m")?;
    let k: usize = k.parse().ok()?;
    let mut m = if (100..105).contains(&k) {
        thread_extra(&format!("{mailbox}-t8"), now).into_iter().nth(k - 100)?
    } else if k >= 200 {
        thread_extra(&format!("{mailbox}-t{}", (k - 200) / 10), now).into_iter().nth((k - 200) % 10)?
    } else { return None };
    let first = m["from"][0]["name"].as_str().unwrap_or("").split(' ').next().unwrap_or("").to_string();
    let preview = m["preview"].as_str().unwrap_or("").to_string();
    if k == 104 && crate::ui::demo::mockup_html() {
        // the body menu's shots: the digest's page (a link, a mail link, pictures, a quote)
        digest_html(&mut m);
    } else if k == 104 {
        let html = format!("<html><body style=\"font-family:Segoe UI,sans-serif\"><p>Hi Robin,</p><p>{preview}</p><p>The restore log is on the shared drive. Next I will check that the whole mail spool came across, then we can turn the old box off.</p><p>Thanks,<br>{first}</p></body></html>");
        m["htmlBody"] = json!([{"partId": "1", "type": "text/html"}]);
        m["textBody"] = json!([{"partId": "1", "type": "text/html"}]);
        m["bodyValues"] = json!({"1": {"value": html}});
    } else {
        let text = format!("Hi Robin,\n\n{preview}\n\nThanks,\n{first}");
        m["textBody"] = json!([{"partId": "1", "type": "text/plain"}]);
        m["htmlBody"] = json!([{"partId": "1", "type": "text/plain"}]);
        m["bodyValues"] = json!({"1": {"value": text}});
    }
    Some(m)
}

/// The banners mockup's message: marked as spam by the server, a picture to block (on the loopback
/// discard port, so nothing leaves the machine), a read receipt asked for and an invitation.
fn banners(m: &mut Value, text: &str) {
    m["keywords"]["$phishing"] = json!(true);
    m["headers"] = json!([{"name": "X-Spam-Status", "value": "Yes, score=8.2 required=5.0"},
        {"name": "Received", "value": "from relay.example.test by mail.example.com with ESMTP"},
        {"name": "Disposition-Notification-To", "value": "ada.fernwood@example.com"}]);
    let mut files = m["attachments"].as_array().cloned().unwrap_or_default();
    files.push(json!({"name": "invite.ics", "type": "text/calendar", "size": 1_200, "disposition": "attachment", "blobId": "demo-ics-1"}));
    m["attachments"] = json!(files);
    let mut html = String::from("<html><body style=\"font-family:Segoe UI,sans-serif\">");
    // the reply's history is a Gmail quote block, folded by the reader behind its pill
    let (body, quoted) = text.split_once("\n\nOn ").map_or((text, None), |(b, q)| (b, Some(q)));
    for para in body.split("\n\n") { html.push_str(&format!("<p>{}</p>", para.replace('\n', "<br>"))); }
    if let Some(q) = quoted {
        let (attr, quote) = q.split_once("\n> ").unwrap_or((q, ""));
        html.push_str(&format!("<div class=\"gmail_quote\"><div class=\"gmail_attr\">On {attr}</div><blockquote class=\"gmail_quote\" type=\"cite\"><p>{quote}</p></blockquote></div>"));
    }
    html.push_str("<img src=\"http://127.0.0.1:9/pixel.png\" width=\"1\" height=\"1\"></body></html>");
    m["htmlBody"] = json!([{"partId": "1", "type": "text/html"}]);
    m["textBody"] = json!([{"partId": "1", "type": "text/html"}]);
    m["bodyValues"] = json!({"1": {"value": html}});
}

/// A small inline picture (96x48, the brand's brown fading lighter): the digest's "cid:" image.
const DIGEST_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAGAAAAAwCAIAAABhdOiYAAABAUlEQVR42u3QBzoCAACG4f9eUkQKRfHYM1sIIetQ9t577z0O4wa/C3zP857g1UJdAQxR8E/QYn0AhpYaAjC03FgIQytNhTC02hSEobXmIAytt4RgaKM1BEObbUUwtNVWBEPb7cUwtNNRDEO7nWEY2kuHYWg/XQJDB10lMHTYXQpDRz2lMHTcG4Ghk94IDJ32lcHQWX8ZDJ0NRGHofDAKQxeZGAxdZmIwdDVUDkPXw+UwdDNSAUO32QoYustWwtD9aCUMPYzFYehxPA5DT7kEDD3nEjD0MlEFQ6+TVTD0NlUNQ+/5ahj6yCdh6HM6CUNfMykY+p5NwdDPXA0M/c7XwvgDtI0Yp3PgNYoAAAAASUVORK5CYII=";

/// The digest as HTML (`MDMAIL_DEMO=mockups-html`): a web link, a mail link, an inline picture,
/// a remote one on the loopback discard port (blocked, nothing leaves the machine) and a quote.
fn digest_html(m: &mut Value) {
    let html = format!(concat!(
        "<html><body style=\"font-family:Segoe UI,sans-serif\">",
        "<p>Hi Robin,</p><p>This week: a calendar that fits in a terminal, a font viewer and a tiny image tool. ",
        "The lake house picture below is this issue's cover.</p>",
        "<p><img src=\"data:image/png;base64,{png}\" width=\"96\" height=\"48\" alt=\"Cover\"> ",
        "<img src=\"http://127.0.0.1:9/news/hero.png\" width=\"96\" height=\"48\" alt=\"[remote banner]\" style=\"background:#e8eef7\"></p>",
        "<p><a href=\"https://news.example.net/read?issue=48\">Read it online</a> &middot; ",
        "<a href=\"mailto:editor@news.example.net?subject=Feedback\">Write to the editor</a></p>",
        "<blockquote style=\"margin:0 0 0 8px;padding-left:10px;border-left:2px solid #ccc\">Last week's tip: keep your notes in plain text.</blockquote>",
        "<p>Thanks,<br>The Example Digest</p></body></html>"), png = DIGEST_PNG);
    m["htmlBody"] = json!([{"partId": "1", "type": "text/html"}]);
    m["textBody"] = json!([{"partId": "1", "type": "text/html"}]);
    m["bodyValues"] = json!({"1": {"value": html}});
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_000_000;

    #[test]
    fn the_rows_are_the_mockups_in_order_newest_first() {
        let times: Vec<String> = (0..ROWS.len()).map(|k| message(k, "a0-inbox", NOW)["receivedAt"].as_str().unwrap().to_string()).collect();
        assert!(times.windows(2).all(|w| w[0] > w[1]), "{times:?}");
        let m = message(0, "a0-inbox", NOW);
        assert_eq!(m["from"][0]["name"], "Ada Fernwood");
        assert_eq!(m["keywords"]["$flagged"], true);
        assert_eq!(m["keywords"]["$label:work"], true);
        assert!(m["keywords"]["$seen"].is_null());
        assert_eq!(m["attachments"].as_array().unwrap().len(), 3);
        assert_eq!(thread_sizes("a0-inbox")["a0-inbox-t11"], 1);
        assert_eq!(thread_sizes("a0-inbox")["a0-inbox-t8"], 6);
        // the thread mockup's other messages have bodies (a card expands), one of them a page
        assert!(thread_body("a0-inbox-m100", NOW).is_some_and(|m| m["bodyValues"]["1"]["value"].as_str().is_some_and(|t| t.contains("Steps 1 to 3"))));
        assert!(thread_body("a0-inbox-m104", NOW).is_some_and(|m| m["htmlBody"][0]["type"] == "text/html"));
        assert!(thread_body("a0-inbox-m105", NOW).is_none() && thread_body("a0-inbox-m3", NOW).is_none());
    }

    #[test]
    fn the_open_message_has_its_quote_and_no_remote_content() {
        let m = body(0, "a0-inbox", NOW);
        let text = m["bodyValues"]["1"]["value"].as_str().unwrap();
        assert!(text.contains("Budget review (Basil)") && text.contains("\n> Could you send"));
        assert!(!text.contains("http") && m["headers"].is_null());
        assert_eq!(m["to"].as_array().unwrap().len(), 3);
        for k in 0..ROWS.len() {
            let m = body(k, "a0-inbox", NOW);
            let e = m["from"][0]["email"].as_str().unwrap();
            let domain = e.split_once('@').unwrap().1;
            assert!(domain.ends_with("example.com") || domain.ends_with("example.org") || domain.ends_with("example.net") || domain == super::super::demo_senders::BRAND, "{e}");
        }
    }

    #[test]
    fn the_tree_and_the_tags_are_the_sidebars() {
        assert_eq!(TREE[0].5, 12);
        assert!(TREE.iter().all(|t| t.5 <= t.4));
        assert_eq!(TAGS.iter().map(|t| t.1).collect::<Vec<_>>(), ["Work", "Urgent", "Receipts", "Travel", "News", "Family"]);
        for r in &ROWS { for t in r.tags { assert!(TAGS.iter().any(|x| x.0 == *t), "{t}"); } }
        // the nested set is the same tags, some under a tag of their own, one under a level that
        // is only a heading (archive)
        let ids: Vec<&str> = TAGS_NESTED.iter().map(|t| t.0).collect();
        assert!(ids.contains(&"work/clients") && ids.contains(&"work") && ids.contains(&"archive/2025"));
        assert!(ids.iter().any(|id| id.starts_with("archive/")) && !ids.contains(&"archive"));
        assert!(TAGS.iter().all(|t| ids.contains(&t.0)));
    }
}
