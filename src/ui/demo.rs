//! A demo data source, so the window can be seen with no server: `MDMAIL_DEMO=1`, and only
//! together with the automation channel's throwaway profile (`MDMAIL_AUTOMATION=1`, never the
//! user's own profile). It makes up accounts, a nested folder tree with unread counts and a few
//! thousand messages over many dates, all generated (example.com / example.org / example.net),
//! and hands them over in the shapes the server path uses: Mailbox/get objects for
//! `mail::install_mailboxes` (then `mail::folder_rows`, as after a real folder load) and
//! Email/get objects in a `jmap::ListPage` for `mail::list_landed_local`.
//!
//! Pages are generated from (account, folder, index) on demand. Whole-view read marks are kept
//! in memory so later pages and folder counts reflect the write.
use crate::jmap::ListPage;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

static READ_MARKS: LazyLock<Mutex<HashMap<String, HashSet<usize>>>> = LazyLock::new(Mutex::default);
static TAG_EDITS: LazyLock<Mutex<HashMap<String, HashMap<String, bool>>>> = LazyLock::new(Mutex::default);
static MAILBOX_EDITS: LazyLock<Mutex<HashMap<String, Value>>> = LazyLock::new(Mutex::default);

/// Whether the demo source may run: asked for, in an automation run, on a profile that is not
/// the user's own.
pub fn allowed(asked: bool, automation: bool, profile: &str) -> bool {
    asked && automation && !crate::profile::is_default(profile)
}

/// This process runs on the demo source.
pub fn enabled() -> bool {
    let asked = std::env::var("MDMAIL_DEMO").is_ok_and(|v| v == "1" || v == "mockups" || v == "mockups-banners" || v == "mockups-html");
    allowed(asked, crate::automation::enabled(), crate::profile::current())
}

/// The mockup data set runs (`MDMAIL_DEMO=mockups`, `demo_mock`): the first account's Inbox,
/// folders and tags are what `docs/mockups/` shows.
pub fn mockups() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MDMAIL_DEMO").is_ok_and(|v| v == "mockups" || v == "mockups-banners" || v == "mockups-html") && enabled())
}

/// The mockup set with every reader banner on its first message (`MDMAIL_DEMO=mockups-banners`,
/// for the banners mockup only): spam, remote images, a read receipt and an invitation.
pub fn mockup_banners() -> bool { mockups() && std::env::var("MDMAIL_DEMO").is_ok_and(|v| v == "mockups-banners") }

/// The mockup set with the digest (the third message) as an HTML page with a web link, a mail
/// link, an inline picture, a blocked remote one and a quote (`MDMAIL_DEMO=mockups-html`, for the
/// body menu's shots, v29-bodymenu).
pub fn mockup_html() -> bool { mockups() && std::env::var("MDMAIL_DEMO").is_ok_and(|v| v == "mockups-html") }

pub fn avatar_host() -> &'static str { if mockups() { super::demo_senders::SERVER } else { "" } }

fn is_mock_inbox(mailbox: &str) -> bool { mockups() && mailbox == mailbox_id(0, "inbox") }

/// A made-up account.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub name: String,
    pub email: String,
    /// The JMAP account id its folders are under.
    pub id: String,
    /// The pin and state scope (`Client::state_key` on the server path).
    pub scope: String,
}

const ACCOUNTS: [(&str, &str); 3] = [
    ("Robin Ashgrove", "robin@example.com"),
    ("Robin (work)", "r.ashgrove@example.org"),
    ("Support desk", "support@example.org"),
];

pub fn accounts() -> Vec<Account> {
    ACCOUNTS.iter().enumerate().map(|(i, (name, email))| Account {
        name: name.to_string(),
        email: email.to_string(),
        id: format!("demo{i}"),
        scope: format!("https://demo.example.invalid\n{email}\ndemo{i}"),
    }).collect()
}

/// One folder of the made-up tree: (key, name, parent key, role, messages).
type Spec = (&'static str, &'static str, &'static str, &'static str, usize);

const TREE: [Spec; 20] = [
    ("inbox", "Inbox", "", "inbox", 1800),
    ("team", "Team", "inbox", "", 140),
    ("drafts", "Drafts", "", "drafts", 6),
    ("sent", "Sent", "", "sent", 420),
    ("archive", "Archive", "", "archive", 1200),
    ("junk", "Junk", "", "junk", 35),
    ("trash", "Trash", "", "trash", 60),
    ("projects", "Projects", "", "", 90),
    ("q3", "Q3 report", "projects", "", 48),
    ("offsite", "Offsite", "projects", "", 22),
    ("venue", "Venue", "offsite", "", 9),
    ("receipts", "Receipts", "", "", 130),
    ("travel", "Travel", "", "", 44),
    ("clients", "Clients", "", "", 12),
    ("acme", "Acme", "clients", "", 75),
    ("globex", "Globex", "clients", "", 60),
    ("invoices", "Invoices", "globex", "", 33),
    ("newsletters", "Newsletters", "", "", 300),
    ("books", "Book club", "", "", 18),
    ("archive2025", "2025", "archive", "", 210),
];

/// The second and third accounts get smaller trees: the first few folders, fewer messages.
fn tree_of(account: usize) -> Vec<Spec> {
    match account {
        0 if mockups() => super::demo_mock::TREE.iter().map(|&(k, n, p, r, c, _)| (k, n, p, r, c)).collect(),
        0 => TREE.to_vec(),
        _ => TREE.iter().filter(|s| s.3 != "" || ["projects", "receipts", "q3"].contains(&s.0))
            .map(|&(k, n, p, r, c)| (k, n, p, r, c / (account * 3))).collect(),
    }
}

fn mailbox_id(account: usize, key: &str) -> String { format!("a{account}-{key}") }

/// The account's folders as Mailbox/get returns them (with the counts of the generated mail).
pub fn mailboxes(account: usize) -> Vec<Value> {
    tree_of(account).iter().enumerate().map(|(i, &(key, name, parent, role, n))| {
        let id = mailbox_id(account, key);
        let mut unread = (0..n).filter(|&k| !seen(account, &id, k, role)).count();
        // the mockups' counts (12 in the Inbox, 2 drafts, 3 in Spam)
        if mockups() && account == 0 { unread = super::demo_mock::TREE.iter().find(|t| t.0 == key).map(|t| t.5).unwrap_or(unread); }
        unread = unread.saturating_sub(READ_MARKS.lock().unwrap().get(&id).map_or(0, HashSet::len));
        json!({
            "id": id,
            "name": name,
            "parentId": if parent.is_empty() { Value::Null } else { json!(mailbox_id(account, parent)) },
            "role": if role.is_empty() { Value::Null } else { json!(role) },
            "sortOrder": i,
            "totalEmails": total(account, &id),
            "unreadEmails": unread,
            "totalThreads": n,
            "unreadThreads": unread,
            "isSubscribed": true,
            "myRights": {"mayReadItems": true, "mayAddItems": true, "mayRemoveItems": true, "maySetSeen": true,
                "maySetKeywords": true, "mayCreateChild": true, "mayRename": true, "mayDelete": role.is_empty(), "maySubmit": true},
        })
    }).collect()
}

/// How many messages a folder holds.
pub fn total(account: usize, mailbox: &str) -> usize {
    if account == 0 && is_mock_inbox(mailbox) { return super::demo_mock::ROWS.iter().map(|r| r.thread).sum(); }
    tree_of(account).iter().find(|s| mailbox_id(account, s.0) == mailbox).map(|s| s.4).unwrap_or(0)
}

fn role_of(account: usize, mailbox: &str) -> &'static str {
    tree_of(account).iter().find(|s| mailbox_id(account, s.0) == mailbox).map(|s| s.3).unwrap_or("")
}

/// splitmix64: a well-mixed number from a seed.
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// A fixture hash (not cryptography): the same made-up numbers for message `k` of a folder each
/// run, one `stream` of them per property (read state, age, the rest).
fn seed(account: usize, mailbox: &str, k: usize, stream: u64) -> u64 {
    let h = mailbox.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    mix(h ^ mix(account as u64 + 1) ^ mix(k as u64 ^ (stream << 40)))
}

fn pick<'a>(list: &[&'a str], n: u64) -> &'a str { list[(n % list.len() as u64) as usize] }

/// Whether message `k` is read: some of the newest are unread, older mail in the Inbox is
/// nearly all read and elsewhere all read; what the user wrote (Sent, Drafts) is always read.
fn seen(account: usize, mailbox: &str, k: usize, role: &str) -> bool {
    if matches!(role, "sent" | "drafts" | "trash") { return true; }
    // the similar-emails run (`similar_run`): the newest unread, the other two read
    if role == "inbox" && SIMILAR_RUN.contains(&k) { return k != SIMILAR_RUN.start; }
    if role == "inbox" && LONG_RUN.contains(&k) { return true; }
    let r = seed(account, mailbox, k, 1) % 100;
    let inbox = role == "inbox";
    match k {
        0..=11 => r < 40,
        12..=59 => r < if inbox { 85 } else { 90 },
        _ if inbox => r < 99,
        _ => true,
    }
}

const PEOPLE: [&str; 16] = [
    "Ada Fernwood", "Delia Marsh", "Elio Brandt", "Hana Ito", "Gus Halloran", "Lena Sorrel", "Ivo Petrak", "Juno Ashby",
    "Kit Morrow", "Basil Quarry", "Mira Okafor", "Tomas Reyes", "Noor Haddad", "Pia Lindqvist", "Ravi Menon", "Sol Abernathy",
];
const SERVICES: [(&str, &str); 6] = [
    ("The Example Digest", "digest@news.example.net"), ("Example Billing", "billing@example.net"),
    ("Example Rail", "tickets@rail.example.net"), ("Example Parcels", "track@parcels.example.net"),
    ("Example Cloud", "noreply@cloud.example.net"), ("Example Bank", "alerts@bank.example.net"),
];
const SUBJECTS: [&str; 20] = [
    "Q3 planning: draft agenda for Thursday", "Re: Venue for the team offsite", "This week: twelve small tools worth a look",
    "Your invoice for November is ready", "Photos from Saturday", "Contract review: two questions", "Your tickets: Wed 2 Dec, 07:48",
    "Book club, December pick", "Re: Server move checklist", "Lunch on Wednesday?", "Slides for the workshop", "Your parcel is on its way",
    "Notes from the design review", "Re: Hiring plan for Q1", "Budget sheet, second pass", "Weekly status", "Re: Re: Room booking",
    "Your statement is available", "Welcome to the team", "Reminder: expenses due Friday",
];
const PREVIEWS: [&str; 10] = [
    "Here is the draft agenda. I moved the budget review to the start so we can finish by 11.",
    "The lake house has room for twelve and a kitchen. They hold the date until Friday.",
    "A calendar that fits in a terminal, a font viewer and a tiny image tool.",
    "Invoice INV-20481 for 14.00 EUR is attached. No action is needed.",
    "Uploaded the good ones. The one by the bridge came out better than I thought.",
    "Clause 4.2 still says thirty days. Was that on purpose, or did the edit get lost?",
    "Coach 5, seat 41. Show this code at the gate. Changes are free until 06:00.",
    "Three votes for the lighthouse one. If nobody objects by Sunday that's it.",
    "Done with steps 1 to 6. DNS is the last one, I'll do it tonight after ten.",
    "There's a new place by the station. They do soup and bread and not much else.",
];

/// How far apart a folder's messages are, on average, in seconds: its mail spans about two
/// years, so the dates fall in today, yesterday, this week, earlier months and last year.
fn gap_secs(n: usize) -> i64 { (2 * 365 * 24 * 3600 / n.max(1) as i64).clamp(600, 30 * 24 * 3600) }

/// Message `k` (0 is the newest) of a folder, as Email/get returns it, received relative to
/// `now` (seconds since the epoch).
pub fn message(account: usize, mailbox: &str, k: usize, now: i64) -> Value {
    let mut message = fixture_message(account, mailbox, k, now);
    if READ_MARKS.lock().unwrap().get(mailbox).is_some_and(|marks| marks.contains(&k)) {
        message["keywords"]["$seen"] = json!(true);
    }
    if let Some(edits) = message["id"].as_str().and_then(|id| TAG_EDITS.lock().unwrap().get(id).cloned()) {
        for (key, on) in edits {
            if on { message["keywords"][key] = json!(true); }
            else if let Some(keywords) = message["keywords"].as_object_mut() { keywords.remove(&key); }
        }
    }
    if let Some(boxes) = message["id"].as_str().and_then(|id| MAILBOX_EDITS.lock().unwrap().get(id).cloned()) {
        message["mailboxIds"] = boxes;
    }
    message
}

pub fn edit_tags(ids: &[String], keyword: &str, on: bool) {
    let mut tags = TAG_EDITS.lock().unwrap();
    for id in ids {
        tags.entry(id.clone()).or_default().insert(keyword.to_string(), on);
    }
}

pub fn move_tagged(ids: &[String], action: &str, scope: &[(String, String)], archive_mode: &str, now: i64) {
    for id in ids {
        let Some(mut message) = body(id, now) else { continue; };
        crate::mail::project_move(&mut message, id, action, scope, archive_mode);
        MAILBOX_EDITS.lock().unwrap().insert(id.clone(), message["mailboxIds"].clone());
    }
}

pub fn restore_tagged_moves(rows: &[(usize, Value)]) {
    let mut edited = MAILBOX_EDITS.lock().unwrap();
    for message in rows.iter().flat_map(|(_, row)| crate::thread_rows::members(row)) {
        if let Some(id) = message["id"].as_str() {
            if let Some(boxes) = edited.get_mut(id) { *boxes = message["mailboxIds"].clone(); }
        }
    }
}

fn fixture_message(account: usize, mailbox: &str, k: usize, now: i64) -> Value {
    if account == 0 && is_mock_inbox(mailbox) {
        let n = super::demo_mock::ROWS.len();
        if k < n { return super::demo_mock::message(k, mailbox, now); }
        if let Some(reply) = super::demo_mock::replies(mailbox, now).nth(k - n) { return reply; }
    }
    let role = role_of(account, mailbox);
    let n = total(account, mailbox);
    let gap = gap_secs(n);
    // newest first: message k is at least k gaps old, never older than the next one
    // (the similar-emails run: two minutes apart, after the first of them)
    let (ak, shift) = if role == "inbox" && SIMILAR_RUN.contains(&k) { (SIMILAR_RUN.start, 120 * (k - SIMILAR_RUN.start) as i64) }
        else if role == "inbox" && LONG_RUN.contains(&k) { (LONG_RUN.start, 300 * (k - LONG_RUN.start) as i64) } else { (k, 0) };
    let age = ak as i64 * gap + (seed(account, mailbox, ak, 2) % (gap as u64 * 9 / 10).max(1)) as i64 + 120 + shift;
    let at = chrono::DateTime::from_timestamp(now - age, 0).unwrap_or_default();
    let me = ACCOUNTS[account.min(ACCOUNTS.len() - 1)];
    let r = seed(account, mailbox, k, 3);
    let (from_name, from_email) = if mockups() && account == 0 && role == "junk" && k == 0 {
        ("Delia Marsh".to_string(), super::demo_senders::GRAVATAR.to_string())
    } else if role == "sent" || role == "drafts" {
        (me.0.to_string(), me.1.to_string())
    } else if r % 4 == 0 {
        let (n, e) = SERVICES[(r / 4 % SERVICES.len() as u64) as usize];
        (n.to_string(), e.to_string())
    } else {
        let name = pick(&PEOPLE, r / 4);
        let first = name.split(' ').next().unwrap_or(name).to_lowercase();
        let domain = ["example.com", "example.org", "example.net"][(r % 3) as usize];
        (name.to_string(), format!("{first}@{domain}"))
    };
    let to = if role == "sent" || role == "drafts" {
        let name = pick(&PEOPLE, r / 7);
        json!([{"name": name, "email": format!("{}@example.com", name.split(' ').next().unwrap_or("x").to_lowercase())}])
    } else {
        json!([{"name": me.0, "email": me.1}])
    };
    let id = format!("{mailbox}-m{k}");
    let mut keywords = serde_json::Map::new();
    if seen(account, mailbox, k, role) { keywords.insert("$seen".into(), json!(true)); }
    if r % 17 == 0 { keywords.insert("$flagged".into(), json!(true)); }
    if r % 11 == 0 && role != "sent" { keywords.insert("$answered".into(), json!(true)); }
    if role == "drafts" { keywords.insert("$draft".into(), json!(true)); }
    // a few inbox rows carry tags, as the mockups' Work and Urgent (the default tags' ids: blue, red)
    if role == "inbox" && k % 4 == 1 { keywords.insert("$label:blue".into(), json!(true)); }
    if role == "inbox" && k % 7 == 3 { keywords.insert("$label:red".into(), json!(true)); }
    let attach = r % 5 == 0;
    let files: Vec<Value> = if attach { attachments_of(r) } else { Vec::new() };
    let subject = pick(&SUBJECTS, r / 13);
    let mut v = json!({
        "id": id,
        // two or three messages to a conversation now and then
        "threadId": format!("{mailbox}-t{}", if r % 3 == 0 { k / 2 } else { k + 100_000 }),
        "mailboxIds": {mailbox: true},
        "keywords": keywords,
        "from": [{"name": from_name, "email": from_email}],
        "to": to,
        "subject": if role == "drafts" && k == 0 { String::new() } else { subject.to_string() },
        "preview": pick(&PREVIEWS, r / 29),
        "receivedAt": at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "sentAt": at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "size": 2_000 + r % 180_000,
        "hasAttachment": attach,
        "attachments": files,
    });
    if role == "inbox" && k < SPECIALS { special(&mut v, k, me); }
    if role == "inbox" && SIMILAR_RUN.contains(&k) { similar_run(&mut v, k); }
    if role == "inbox" && LONG_RUN.contains(&k) { long_run(&mut v, k); }
    v
}

/// The Inbox rows right after the specials: three notifications from one address with one
/// subject, each its own conversation, a few minutes apart (Settings > Message list > Also group
/// similar emails folds them into one row, "no.reply 3"). The conversation of three just above
/// them (`special`) is a conversation row: it stays its own row.
pub const SIMILAR_RUN: std::ops::Range<usize> = SPECIALS..SPECIALS + 3;

/// A longer run right under it: five read "Card payment declined" alerts, five minutes apart.
/// Opened, the four older fold behind a "more messages" divider (`thread_view::fold`).
pub const LONG_RUN: std::ops::Range<usize> = SIMILAR_RUN.end..SIMILAR_RUN.end + 5;

fn long_run(v: &mut Value, k: usize) {
    let i = k - LONG_RUN.start;
    let mailbox = v["mailboxIds"].as_object().and_then(|o| o.keys().next().cloned()).unwrap_or_default();
    v["threadId"] = json!(format!("{mailbox}-tdeclined{i}"));
    v["from"] = json!([{"name": "Example Bank", "email": "alerts@bank.example.net"}]);
    v["to"] = json!([{"name": ACCOUNTS[0].0, "email": ACCOUNTS[0].1}]);
    v["subject"] = json!("Card payment declined");
    v["preview"] = json!(format!("A card payment of {}.00 EUR was declined. No money left your account.", 12 + 7 * i));
    v["keywords"] = json!({"$seen": true});
    v["hasAttachment"] = json!(false);
    v["attachments"] = json!([]);
}

fn similar_run(v: &mut Value, k: usize) {
    const IDS: [&str; 3] = ["5997229", "5997219", "5997227"];
    let i = k - SIMILAR_RUN.start;
    let mailbox = v["mailboxIds"].as_object().and_then(|o| o.keys().next().cloned()).unwrap_or_default();
    v["threadId"] = json!(format!("{mailbox}-tsimilar{i}"));
    v["from"] = json!([{"email": "no.reply@pay.example.net"}]);
    v["to"] = json!([{"name": ACCOUNTS[0].0, "email": ACCOUNTS[0].1}]);
    v["subject"] = json!("Payment edited");
    v["preview"] = json!(format!("Dear customer, The payment with ID: {} is edited. See the new amount in your account.", IDS[i]));
    v["keywords"] = if i == 0 { json!({"$label:pink": true}) } else { json!({"$seen": true, "$label:pink": true}) };
    v["hasAttachment"] = json!(false);
    v["attachments"] = json!([]);
}

pub fn mark_hits_read(account: usize, hits: &[(String, usize)], now: i64) -> usize {
    let mut marks = READ_MARKS.lock().unwrap();
    hits.iter().filter(|(id, k)| {
        fixture_message(account, id, *k, now)["keywords"]["$seen"] != true
            && marks.entry(id.clone()).or_default().insert(*k)
    }).count()
}

/// The demo's suggestion sources: its people as contacts, a group of three, and two addresses
/// written to before.
pub fn recipients() -> crate::recipients::Sources {
    let addr = |n: &str| format!("{}@example.com", n.split(' ').next().unwrap_or("x").to_lowercase());
    let contacts: Vec<(String, String)> = PEOPLE.iter().map(|n| (n.to_string(), addr(n))).collect();
    crate::recipients::Sources {
        contacts,
        groups: vec![],
        recent: vec![("".into(), "orders@shop.example.net".into()), ("Quinn Avery".into(), "quinn@partner.example.org".into())],
        ..Default::default()
    }
}

/// The files a message with attachments carries: one to three of a few kinds.
fn attachments_of(r: u64) -> Vec<Value> {
    const FILES: [(&str, &str, u64); 5] = [
        ("Budget-2026.xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", 64_000),
        ("Q3-agenda-draft.pdf", "application/pdf", 182_000),
        ("lake-house.jpg", "image/jpeg", 1_240_000),
        ("notes.txt", "text/plain", 2_300),
        ("photos.zip", "application/zip", 8_400_000),
    ];
    let n = 1 + (r / 7 % 3) as usize;
    (0..n).map(|i| {
        let (name, ty, size) = FILES[((r / 11) as usize + i * 2) % FILES.len()];
        json!({"name": name, "type": ty, "size": size, "disposition": "attachment", "blobId": format!("demo-blob-{i}")})
    }).collect()
}

const PARAGRAPHS: [&str; 6] = [
    "I went through the notes from last time and put the open points at the top, so we can deal with them first and keep the rest short.",
    "If anything is missing, add it to the shared file before Wednesday evening. The numbers in column F are still estimates; Basil will have the real ones by Friday.",
    "The room on the third floor is free from nine. Bring a laptop if you want to show something; the screen there takes HDMI and nothing else.",
    "One more thing: the old address stops working at the end of the month. Anything that still goes there should be moved over before then.",
    "No rush on this. Next week is fine, as long as it is before the 14th.",
    "Let me know if the times do not work for you and I will move things around.",
];

/// Message `id` (as the list names it) with what the reader shows: its body parts and values,
/// a Cc line now and then, as Email/get with the body properties returns it. Every sixth
/// message is HTML only, as a newsletter is, so the reader's text fallback is seen. None for an
/// id the demo did not make.
pub fn body(id: &str, now: i64) -> Option<Value> {
    if id == LONG_ID { return None; }
    let (mailbox, k) = id.rsplit_once("-m")?;
    let k: usize = k.parse().ok()?;
    let account: usize = mailbox.strip_prefix('a')?.split('-').next()?.parse().ok()?;
    if account == 0 && is_mock_inbox(mailbox) {
        return if k < super::demo_mock::ROWS.len() { Some(super::demo_mock::body(k, mailbox, now)) }
            else { super::demo_mock::thread_body(id, now) };
    }
    if k >= total(account, mailbox) { return None; }
    let mut m = message(account, mailbox, k, now);
    let r = seed(account, mailbox, k, 3);
    let from = m["from"][0]["name"].as_str().unwrap_or("").split(' ').next().unwrap_or("").to_string();
    let me = ACCOUNTS[account.min(ACCOUNTS.len() - 1)].0.split(' ').next().unwrap_or("").to_string();
    let paras: Vec<&str> = (0..2 + (r % 3) as usize).map(|i| PARAGRAPHS[((r / 3) as usize + i) % PARAGRAPHS.len()]).collect();
    let preview = m["preview"].as_str().unwrap_or("").to_string();
    // Give the two-message Trash thread an HTML card for the mockups' reader tests.
    let trash_html_card = mockups() && mailbox == "a1-trash" && k == 15;
    if let Some(html) = special_html(&m, k, &me) {
        m["htmlBody"] = json!([{"partId": "1", "type": "text/html"}]);
        m["textBody"] = json!([{"partId": "1", "type": "text/html"}]);
        m["bodyValues"] = json!({"1": {"value": html}});
    } else if r % 6 == 0 || trash_html_card {
        let mut html = format!("<html><head><style>p{{margin:0 0 12px}}</style></head><body><p>Hi {me},</p><p>{preview}</p>");
        for p in &paras { html.push_str(&format!("<p>{p}</p>")); }
        html.push_str(&format!("<p>Thanks,<br>{from}</p></body></html>"));
        m["htmlBody"] = json!([{"partId": "1", "type": "text/html"}]);
        // no text alternative: JMAP lists the HTML part as the text body too
        m["textBody"] = json!([{"partId": "1", "type": "text/html"}]);
        m["bodyValues"] = json!({"1": {"value": html}});
    } else {
        let mut text = format!("Hi {me},\n\n{preview}\n\n");
        for p in &paras { text.push_str(p); text.push_str("\n\n"); }
        text.push_str(&format!("Thanks,\n{from}\n\n> On an earlier day, {me} wrote:\n> Could you send this a day or two early this time?"));
        m["textBody"] = json!([{"partId": "1", "type": "text/plain"}]);
        m["htmlBody"] = json!([{"partId": "1", "type": "text/plain"}]);
        m["bodyValues"] = json!({"1": {"value": text}});
    }
    if r % 4 == 1 {
        let name = pick(&PEOPLE, r / 5);
        m["cc"] = json!([{"name": name, "email": format!("{}@example.org", name.split(' ').next().unwrap_or("x").to_lowercase())}]);
    }
    Some(m)
}

// ---------------- the reader's demo messages (U5) ----------------

/// The newest messages of every Inbox are made for the reader's checks: a newsletter with remote
/// pictures and a list header, a phishing-like message (reported: links off) with a spam verdict
/// and a risky attachment,
/// a calendar invitation, and a conversation of three whose newest has a picture, a PDF and a
/// read-receipt request.
pub const SPECIALS: usize = 6;

/// The conversation's picture (a made-up blob the demo draws itself).
pub const DEMO_IMAGE_BLOB: &str = "demo-img-1";

fn special(v: &mut Value, k: usize, me: (&str, &str)) {
    let thread = format!("{}-tspecial", v["mailboxIds"].as_object().and_then(|o| o.keys().next().cloned()).unwrap_or_default());
    match k {
        0 => {
            v["from"] = json!([{"name": "The Example Digest", "email": "digest@news.example.net"}]);
            v["subject"] = json!("This week: twelve small tools worth a look");
            v["preview"] = json!("A calendar that fits in a terminal, a font viewer and a tiny image tool.");
            v["headers"] = json!([{"name": "List-Unsubscribe", "value": "<https://news.example.net/unsub?u=42>"}, {"name": "List-Unsubscribe-Post", "value": "List-Unsubscribe=One-Click"}]);
            v["hasAttachment"] = json!(false);
            v["attachments"] = json!([]);
        }
        1 => {
            v["from"] = json!([{"name": "Example Bank Security", "email": "security@examp1e-bank.example.net"}]);
            v["subject"] = json!("Action required: confirm your account today");
            v["preview"] = json!("We noticed unusual sign-in activity. Confirm your details within 24 hours or your account will be suspended.");
            v["keywords"]["$phishing"] = json!(true);
            v["headers"] = json!([
                {"name": "X-Spam-Status", "value": "Yes, score=8.4 required=5.0"},
                {"name": "Received", "value": "from examp1e-bank.example.net by mail.example.com with ESMTP"}
            ]);
            // a name that runs a program behind a harmless-looking one (the "Open anyway?" check)
            v["hasAttachment"] = json!(true);
            v["attachments"] = json!([{"name": "invoice.pdf.hta", "type": "application/octet-stream", "size": 4_100, "disposition": "attachment", "blobId": "demo-hta-1"}]);
        }
        2 => {
            v["from"] = json!([{"name": "Delia Marsh", "email": "delia@example.org"}]);
            v["subject"] = json!("Invitation: Design review, Thursday 10:00");
            v["preview"] = json!("Let's go through the new reader together. Bring your notes.");
            v["hasAttachment"] = json!(true);
            v["attachments"] = json!([{"name": "invite.ics", "type": "text/calendar", "size": 1_200, "disposition": "attachment", "blobId": "demo-ics-1"}]);
        }
        _ => {
            v["threadId"] = json!(thread);
            v["subject"] = json!(if k == 5 { "Photos from the offsite" } else { "Re: Photos from the offsite" });
            v["from"] = json!([if k == 4 { json!({"name": me.0, "email": me.1}) } else { json!({"name": "Hana Ito", "email": "hana@example.com"}) }]);
            v["to"] = json!([{"name": me.0, "email": me.1}, {"name": "Elio Brandt", "email": "elio@example.net"}]);
            v["cc"] = json!([{"name": "Delia Marsh", "email": "delia@example.org"}]);
            v["preview"] = json!(match k {
                3 => "Here are the two I promised, and the agenda for next time.",
                4 => "Lovely, thank you! Can you send the one by the lake?",
                _ => "We had a great time. I'll send the photos once I've sorted them.",
            });
            if k == 3 {
                v["headers"] = json!([{"name": "Disposition-Notification-To", "value": "hana@example.com"}, {"name": "Return-Path", "value": "<hana@example.com>"}]);
                v["hasAttachment"] = json!(true);
                v["attachments"] = json!([
                    {"name": "lake-house.jpg", "type": "image/jpeg", "size": 48_200, "disposition": "attachment", "blobId": DEMO_IMAGE_BLOB},
                    {"name": "Q3-agenda-draft.pdf", "type": "application/pdf", "size": 182_000, "disposition": "attachment", "blobId": "demo-pdf-1"},
                ]);
            } else {
                v["hasAttachment"] = json!(false);
                v["attachments"] = json!([]);
            }
        }
    }
}

/// The HTML body of a special message (None: the ordinary body). Its "remote" pictures are on
/// the loopback discard port: blocked or shown, nothing leaves the machine.
fn special_html(m: &Value, k: usize, me: &str) -> Option<String> {
    let inbox = m["mailboxIds"].as_object().is_some_and(|o| o.keys().any(|b| b.ends_with("-inbox")));
    if !inbox || k >= SPECIALS { return None; }
    let font = "font-family:Segoe UI,sans-serif;color:#222";
    Some(match k {
        0 => format!(concat!(
            "<html><body style=\"{f};background:#fff\"><div style=\"max-width:560px;margin:0 auto\">",
            "<img src=\"http://127.0.0.1:9/news/hero.png\" width=\"560\" height=\"180\" alt=\"[The Example Digest banner]\" style=\"display:block;background:#e8eef7\">",
            "<h2 style=\"color:#0f6cbd\">Twelve small tools worth a look</h2><p>Hi {me}, this week: a calendar that fits in a terminal, a font viewer and a tiny image tool.</p>",
            "<p><img src=\"http://127.0.0.1:9/news/tool1.png\" width=\"120\" height=\"80\" alt=\"[tool picture]\" style=\"background:#eee\"> ",
            "<img src=\"http://127.0.0.1:9/news/tool2.png\" width=\"120\" height=\"80\" alt=\"[tool picture]\" style=\"background:#eee\"></p>",
            "<p><a href=\"https://news.example.net/read?issue=48\">Read it online</a> &middot; <a href=\"mailto:editor@news.example.net?subject=Feedback\">Write to the editor</a></p>",
            "</div></body></html>"), f = font, me = me),
        1 => concat!(
            "<html><body style=\"font-family:Arial,sans-serif;color:#222;background:#fff\"><p><b>Dear customer,</b></p><p>We noticed unusual sign-in activity on your account. ",
            "Confirm your details within 24 hours or your account will be suspended.</p>",
            "<p><a href=\"https://examp1e-bank.example.net/login\" style=\"background:#c00;color:#fff;padding:8px 14px;text-decoration:none\">Confirm now</a></p>",
            "<p style=\"color:#888;font-size:11px\">Example Bank Security Team</p></body></html>").to_string(),
        2 => format!("<html><body style=\"{font}\"><p>Hi {me},</p><p>Let us go through the new reader together on Thursday at 10:00 in the room on the third floor. Bring your notes.</p><p>Delia</p></body></html>"),
        3 => format!("<html><body style=\"{font}\"><p>Hi {me},</p><p>Here are the two I promised: the picture of the lake house and the agenda for next time.</p><p>Hana</p></body></html>"),
        4 => format!("<html><body style=\"{font}\"><p>Lovely, thank you! Can you send the one by the lake?</p></body></html>"),
        _ => format!("<html><body style=\"{font}\"><p>We had a great time. I will send the photos once I have sorted them.</p><p>Hana</p></body></html>"),
    })
}

/// The invitation of the demo's invite message (the event as the server would read it).
pub fn invite_event(id: &str, now: i64) -> Option<Value> {
    let (mailbox, k) = id.rsplit_once("-m")?;
    if !mailbox.ends_with("-inbox") || ((k != "2" || mockups()) && !(k == "0" && mockup_banners())) { return None; }
    let at = chrono::DateTime::from_timestamp(now + 3 * 24 * 3600, 0)?.format("%Y-%m-%dT10:00:00").to_string();
    Some(json!({"title": "Design review", "start": at, "duration": "PT1H", "timeZone": "Etc/UTC",
        "locations": {"l1": {"name": "Room 3.14, third floor"}},
        "participants": {
            "o": {"name": "Delia Marsh", "email": "delia@example.org", "roles": {"owner": true, "attendee": true}, "participationStatus": "accepted"},
            "me": {"name": "Robin Ashgrove", "email": "robin@example.com", "roles": {"attendee": true}, "participationStatus": "needs-action"}}}))
}

/// A made-up picture for a demo blob (no download): sky over water, as PNG bytes.
pub fn image_bytes(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        let t = y as f32 / h.max(1) as f32;
        if y > h * 2 / 3 { image::Rgba([40 + (x % 40) as u8, 90, 140, 255]) } else { image::Rgba([(120.0 + 100.0 * t) as u8, (170.0 + 50.0 * t) as u8, 230 - (60.0 * t) as u8, 255]) }
    });
    let mut out = Vec::new();
    let _ = img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png);
    out
}

/// What a demo attachment's bytes are (no download): the picture, or a short text.
pub fn blob_bytes(blob: &str, name: &str) -> Vec<u8> {
    if blob == DEMO_IMAGE_BLOB { image_bytes(640, 420) } else { format!("mdmail demo file: {name}\r\n").into_bytes() }
}

/// The id of the made-up long message (`long_message`).
pub const LONG_ID: &str = "demo-long";

/// A plain-text message about `bytes` long (numbered lines of prose), for timing the reader on
/// long mail. Not in any folder.
pub fn long_message(bytes: usize, now: i64) -> Value {
    let mut text = String::with_capacity(bytes + 200);
    let mut i = 0;
    while text.len() < bytes {
        text.push_str(&format!("{:05} {}\n", i, PARAGRAPHS[i % PARAGRAPHS.len()]));
        i += 1;
    }
    let at = chrono::DateTime::from_timestamp(now, 0).unwrap_or_default().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    json!({
        "id": LONG_ID, "threadId": LONG_ID, "keywords": {"$seen": true},
        "from": [{"name": "Example Logs", "email": "logs@example.net"}], "to": [{"name": "Robin Ashgrove", "email": "robin@example.com"}],
        "subject": format!("A long message ({} KB)", text.len() / 1024), "preview": "00000", "receivedAt": at, "sentAt": at,
        "size": text.len(), "hasAttachment": false, "attachments": [],
        "textBody": [{"partId": "1", "type": "text/plain"}], "htmlBody": [{"partId": "1", "type": "text/plain"}],
        "bodyValues": {"1": {"value": text}},
    })
}

/// The messages of an account a search for `text` finds (in the subject, the preview, the
/// sender's name or address, any case), newest first, as (folder, index) pairs. An empty search
/// finds nothing.
pub fn search(account: usize, login: &str, text: &str, now: i64, folder: Option<&str>) -> Vec<(String, usize)> {
    let needle = text.trim().to_lowercase();
    if needle.is_empty() { return Vec::new(); }
    let parsed = crate::gsearch::parse(text);
    if parsed.has_operators { return search_terms(account, login, &parsed, now, folder); }
    let mut hits: Vec<(i64, String, usize)> = Vec::new();
    let allows = |id: &str, role: &str| folder.map_or(!matches!(role, "junk" | "trash"), |f| f == id);
    for (id, k, m) in search_messages(account, now, allows) {
        let hay = [&m["subject"], &m["preview"], &m["from"][0]["name"], &m["from"][0]["email"]];
        if hay.iter().any(|v| v.as_str().is_some_and(|s| s.to_lowercase().contains(&needle))) {
            let at = chrono::DateTime::parse_from_rfc3339(m["receivedAt"].as_str().unwrap_or("")).map(|t| t.timestamp()).unwrap_or(0);
            hits.push((at, id, k));
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    hits.into_iter().map(|(_, id, k)| (id, k)).collect()
}

pub fn tag_hits(account: usize, tag: &str, now: i64) -> Vec<(String, usize)> {
    let mut hits: Vec<_> = tree_of(account).iter().flat_map(|(key, ..)| {
        let id = mailbox_id(account, key);
        (0..total(account, &id)).map(move |k| (id.clone(), k))
    }).filter_map(|(id, k)| {
        let m = message(account, &id, k, now);
        crate::tags::has(&m, tag).then(|| (m["receivedAt"].as_str().unwrap_or("").to_string(), id, k))
    }).collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    hits.into_iter().map(|(_, id, k)| (id, k)).collect()
}

pub fn unified_hits(account: usize, login: &str, folder: &str, now: i64, text: Option<&str>) -> Vec<(String, usize)> {
    let boxes = mailboxes(account);
    let site = crate::mail::folder_scope();
    let configured = crate::shared_mail::all_folder_ids(&crate::settings::Settings::load(), &site, None);
    let folders = if folder == crate::unified::FOLDER_ID { vec![inbox(account)] }
        else { configured.unwrap_or_else(|| crate::shared_mail::default_all_folders(&boxes)) };
    let mut hits: Vec<_> = folders.iter().flat_map(|id| match text {
        Some(text) => search(account, login, text, now, Some(id)),
        None => (0..total(account, id)).map(|k| (id.clone(), k)).collect(),
    }).filter_map(|(id, k)| {
        let m = message(account, &id, k, now);
        let shown = match folder {
            crate::unified::UNREAD_FOLDER => m["keywords"]["$seen"] != true,
            crate::unified::STARRED_FOLDER => m["keywords"]["$flagged"] == true,
            _ => true,
        };
        shown.then(|| (m["receivedAt"].as_str().unwrap_or("").to_string(), id, k))
    }).collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    hits.into_iter().map(|(_, id, k)| (id, k)).collect()
}

/// The messages the query syntax finds (`from:`, `subject:`, `has:attachment`, `is:unread`,
/// `is:starred`, `after:`, `before:`; the other words must each be in the subject, the preview or
/// the sender), newest first: the server's filter, for the demo.
fn search_terms(account: usize, login: &str, p: &crate::gsearch::Parsed, now: i64, folder: Option<&str>) -> Vec<(String, usize)> {
    let mut hits: Vec<(i64, String, usize)> = Vec::new();
    let request = crate::mail_scope::Request { query: p.clone(), ..Default::default() };
    let Ok(tag_conditions) = request.tag_conditions(login) else { return Vec::new(); };
    let has = |v: &Value, s: &str| v.as_str().is_some_and(|x| x.to_lowercase().contains(&s.to_lowercase()));
    let allows = |id: &str, role: &str| {
        let spam_or_trash = matches!(role, "junk" | "trash");
        if let Some(want) = p.mailbox_role {
            role == want
        } else if let Some(f) = folder {
            f == id || (p.include_trash_and_junk && spam_or_trash)
        } else { p.include_trash_and_junk || !spam_or_trash }
    };
    for (id, k, m) in search_messages(account, now, allows) {
        let f = &m["from"][0];
        let day = m["receivedAt"].as_str().unwrap_or("").get(..10).unwrap_or("").to_string();
        let ok = p.terms.iter().all(|t| [&m["subject"], &m["preview"], &f["name"], &f["email"]].iter().any(|v| has(v, t)))
            && p.field_values("from").all(|s| has(&f["name"], s) || has(&f["email"], s))
            && p.field_values("subject").all(|s| has(&m["subject"], s))
            && p.mail.has_attachment.is_none_or(|a| (m["hasAttachment"] == true) == a)
            && p.mail.unread.is_none_or(|u| (m["keywords"]["$seen"] != true) == u)
            && p.mail.starred.is_none_or(|s| (m["keywords"]["$flagged"] == true) == s)
            && (!p.mail.untagged || !crate::tags::has_any(&m))
            && tag_conditions.iter().all(|f| crate::thread_rows::matches(f, &m) == Some(true))
            && p.mail.after.as_ref().is_none_or(|a| day.as_str() >= a.as_str())
            && p.mail.before.as_ref().is_none_or(|b| day.as_str() <= b.as_str());
        if ok {
            let at = chrono::DateTime::parse_from_rfc3339(m["receivedAt"].as_str().unwrap_or("")).map(|t| t.timestamp()).unwrap_or(0);
            hits.push((at, id, k));
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    hits.into_iter().map(|(_, id, k)| (id, k)).collect()
}

fn search_messages(account: usize, now: i64, allows: impl Fn(&str, &str) -> bool) -> impl Iterator<Item = (String, usize, Value)> {
    // Hit pairs keep pointing at the original fixture even when the message moves.
    let inventory: Vec<_> = tree_of(account).iter().map(|(key, _, _, role, _)| (mailbox_id(account, key), *role)).collect();
    let eligible: HashSet<_> = inventory.iter().filter(|(id, role)| allows(id, role)).map(|(id, _)| id.clone()).collect();
    let moved = MAILBOX_EDITS.lock().unwrap().clone();
    inventory.into_iter().flat_map(move |(id, _)| {
        let original_allowed = eligible.contains(&id);
        let positions: Vec<_> = (0..total(account, &id)).filter(|k| {
            if moved.is_empty() { return original_allowed; }
            moved.get(&format!("{id}-m{k}")).map_or_else(|| original_allowed, |boxes|
                boxes.as_object().is_some_and(|boxes| boxes.iter().any(|(b, present)| *present == true && eligible.contains(b))))
        }).collect();
        positions.into_iter().map(move |k| (id.clone(), k, message(account, &id, k, now)))
    })
}

/// A page of search results (`search`), as `page` makes one of a folder.
pub fn search_page(account: usize, hits: &[(String, usize)], pos: usize, n: usize, now: i64, collapse: bool) -> ListPage {
    if collapse { return conversation_page(account, hits.iter().map(|(id, k)| message(account, id, *k, now)), pos, n); }
    let emails: Vec<Value> = hits.iter().skip(pos).take(n).map(|(id, k)| message(account, id, *k, now)).collect();
    let mut threads: HashMap<String, usize> = HashMap::new();
    for m in &emails {
        *threads.entry(m["threadId"].as_str().unwrap_or("").to_string()).or_default() += 1;
    }
    ListPage { emails, total: hits.len(), threads, query_state: None, email_state: None, thread_state: None, can_calculate_changes: false, mail_scope: None }
}

/// A page of a folder's list, newest first, as the server path's first page arrives
/// (`mail::fetch_list`): `n` messages from `pos`, the folder's total, and each conversation's
/// size among them.
pub fn page(account: usize, mailbox: &str, pos: usize, n: usize, now: i64, collapse: bool) -> ListPage {
    let total = total(account, mailbox);
    if collapse { return conversation_page(account, (0..total).map(|k| message(account, mailbox, k, now)), pos, n); }
    if account == 0 && is_mock_inbox(mailbox) {
        let mut all: Vec<_> = (0..total).map(|k| message(account, mailbox, k, now)).collect();
        all.sort_by_key(|m| std::cmp::Reverse(crate::thread_rows::timestamp(m)));
        return ListPage { emails: all.into_iter().skip(pos).take(n).collect(), total, threads: super::demo_mock::thread_sizes(mailbox), ..Default::default() };
    }
    let emails: Vec<Value> = (pos..(pos + n).min(total)).map(|k| message(account, mailbox, k, now)).collect();
    let mut threads: HashMap<String, usize> = HashMap::new();
    for m in &emails {
        *threads.entry(m["threadId"].as_str().unwrap_or("").to_string()).or_default() += 1;
    }
    ListPage { emails, total, threads, query_state: None, email_state: None, thread_state: None, can_calculate_changes: false, mail_scope: None }
}

fn conversation_page(account: usize, emails: impl Iterator<Item = Value>, pos: usize, n: usize) -> ListPage {
    let me = ACCOUNTS[account.min(ACCOUNTS.len() - 1)].1;
    let rows = crate::thread_rows::collapse(emails.collect(), me);
    let total = rows.len();
    let emails: Vec<_> = rows.into_iter().skip(pos).take(n).collect();
    let threads = emails.iter().filter_map(|m| Some((crate::thread_rows::key(m)?.to_string(), crate::thread_rows::members(m).count()))).collect();
    ListPage { emails, total, threads, ..Default::default() }
}

/// The account's Inbox id.
pub fn inbox(account: usize) -> String { mailbox_id(account, "inbox") }

/// Unread mail in the account's Inbox (the account switcher's count).
pub fn inbox_unread(account: usize) -> i64 {
    mailboxes(account).iter().find(|m| m["role"] == "inbox").and_then(|m| m["unreadEmails"].as_i64()).unwrap_or(0)
}

/// The coloured image samples used by the Files mockups.
pub fn files_picture(name: &str) -> Option<crate::ui_types::Raster> {
    let (start, end): ([u8; 3], [u8; 3]) = match name {
        "lake-house.jpg" => ([143, 179, 217], [43, 74, 107]),
        "lake-house-2.jpg" => ([169, 214, 176], [44, 94, 59]),
        "map-route.png" => ([240, 224, 160], [122, 96, 32]),
        _ => return None,
    };
    let picture = image::RgbaImage::from_fn(320, 211, |x, y| {
        let t = 0.77 * y as f32 / 210.0 + 0.23 * x as f32 / 319.0;
        let [r, g, b] = std::array::from_fn(|i| (f32::from(start[i]) * (1.0 - t) + f32::from(end[i]) * t).round() as u8);
        image::Rgba([r, g, b, 255])
    });
    Some(std::sync::Arc::new(picture))
}

/// A one-page PDF for the background Files demo.
pub fn files_pdf() -> Vec<u8> {
    use std::fmt::Write;
    let stream = "BT /F1 20 Tf 65 720 Td (Venue quotes) Tj ET";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".into(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len() + 1),
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        let _ = writeln!(pdf, "{} 0 obj\n{object}\nendobj", i + 1);
    }
    let xref = pdf.len();
    pdf.push_str("xref\n0 6\n0000000000 65535 f \n");
    for offset in offsets { let _ = writeln!(pdf, "{offset:010} 00000 n "); }
    let _ = writeln!(pdf, "trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF");
    pdf.into_bytes()
}

/// The account's files (FileNode, the draft-18 shape Stalwart sends): a few folders, files of
/// the common types, and one item in the trash. The second account has none (an empty drive);
/// the third has no file storage at all (the view's note).
pub fn files(account: usize) -> Option<Vec<Value>> {
    if account == 2 { return None; }
    if account == 1 { return Some(vec![]); }
    let dir = |id: &str, parent: Option<&str>, name: &str| json!({"id": id, "parentId": parent, "name": name, "@type": "Directory", "created": "2026-11-02T08:00:00Z", "modified": "2026-11-20T09:30:00Z"});
    let file = |id: &str, parent: Option<&str>, name: &str, size: u64, day: u32| json!({
        "id": id, "parentId": parent, "name": name, "@type": "File", "blobId": format!("demo-{id}"), "size": size,
        "mediaType": crate::compose::mime_for(name), "created": "2026-11-09T10:00:00Z", "modified": format!("2026-11-{day:02}T14:05:00Z"),
    });
    Some(vec![
        dir("fd-projects", None, "Projects"),
        dir("fd-photos", None, "Photos"),
        dir("fd-receipts", None, "Receipts"),
        dir("fd-offsite", Some("fd-projects"), "Offsite"),
        dir("fd-q3", Some("fd-projects"), "Q3 report"),
        dir("fd-venue", Some("fd-offsite"), "Venue options"),
        dir("fd-travel", Some("fd-offsite"), "Travel"),
        dir("fd-drafts", Some("fd-offsite"), "Old drafts"),
        dir("fd-trash", None, crate::files::TRASH_NAME),
        file("ff-1", None, "Quarterly report.pdf", 1_482_113, 18),
        file("ff-2", None, "Budget 2027.xlsx", 48_902, 21),
        file("ff-3", None, "notes.txt", 2_311, 27),
        file("ff-4", Some("fd-projects"), "Contract draft.docx", 88_410, 12),
        file("ff-5", Some("fd-projects"), "Meeting minutes.txt", 5_120, 25),
        file("ff-6", Some("fd-projects"), "Roadmap.pdf", 402_557, 9),
        file("ff-7", Some("fd-photos"), "Harbour.jpg", 3_204_998, 3),
        file("ff-8", Some("fd-photos"), "Team lunch.png", 1_877_002, 14),
        file("ff-9", Some("fd-trash"), "old draft.txt", 912, 2),
        file("fo-1", Some("fd-offsite"), "lake-house.jpg", 2_400_000, 30),
        file("fo-2", Some("fd-offsite"), "lake-house-2.jpg", 1_900_000, 30),
        file("fo-3", Some("fd-offsite"), "venue-quotes.pdf", 412_000, 29),
        file("fo-4", Some("fd-offsite"), "budget-offsite.xlsx", 64_000, 23),
        file("fo-5", Some("fd-offsite"), "agenda.docx", 38_000, 23),
        file("fo-6", Some("fd-offsite"), "forest-walk.mp4", 88_000_000, 22),
        file("fo-7", Some("fd-offsite"), "map-route.png", 640_000, 22),
        file("fo-8", Some("fd-offsite"), "signatures.zip", 3_100_000, 12),
        file("fo-9", Some("fd-offsite"), "notes.txt", 2_000, 10),
    ])
}

/// The demo's mail storage (used, limit): the mockups' "2.1 GB of 10 GB".
pub fn mail_quota(_account: usize) -> (u64, u64) { (2_100_000_000, 10_000_000_000) }

/// The demo's mail quota as the server's Quota objects (Settings > Account > Storage usage), in
/// the 1024-based units the page shows: the sidebar's "2.1 GB of 10 GB".
pub fn mail_quota_objects(account: usize) -> Vec<serde_json::Value> {
    let (used, total) = mail_quota(account);
    let bin = |v: u64| (v as f64 / 1e9 * 1024f64.powi(3)).round() as u64;
    vec![serde_json::json!({"id": "demo-quota", "resourceType": "octets", "scope": "account", "types": ["Email"], "used": bin(used), "hardLimit": bin(total)})]
}

/// The demo drive's quota: (used, total).
pub fn files_quota(account: usize) -> Option<(u64, u64)> {
    files(account).map(|_| (2_100_000_000, 10_000_000_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_000_000;

    #[test]
    fn only_an_automation_run_on_a_throwaway_profile_may_use_it() {
        assert!(allowed(true, true, "auto-8792"));
        assert!(!allowed(true, false, "auto-8792"), "not without the automation channel");
        assert!(!allowed(true, true, "default"), "never the user's own profile");
        assert!(!allowed(false, true, "auto-8792"));
    }

    #[test]
    fn the_tree_is_nested_and_its_counts_add_up() {
        let boxes = mailboxes(0);
        let ids: Vec<&str> = boxes.iter().filter_map(|m| m["id"].as_str()).collect();
        // every parent exists, and some folders are three deep
        for m in &boxes {
            if let Some(p) = m["parentId"].as_str() { assert!(ids.contains(&p), "{p}"); }
        }
        let depth = |id: &str| { let mut d = 0; let mut cur = id.to_string();
            while let Some(p) = boxes.iter().find(|m| m["id"] == cur.as_str()).and_then(|m| m["parentId"].as_str()) { d += 1; cur = p.into(); } d };
        assert_eq!(depth("a0-venue"), 2);
        assert_eq!(depth("a0-invoices"), 2);
        let total: i64 = boxes.iter().map(|m| m["totalEmails"].as_i64().unwrap()).sum();
        assert!(total > 3000, "a few thousand messages: {total}");
        for m in &boxes {
            let id = m["id"].as_str().unwrap();
            let n = m["totalEmails"].as_u64().unwrap() as usize;
            let unread = (0..n).filter(|&k| message(0, id, k, NOW)["keywords"]["$seen"] != true).count();
            assert_eq!(m["unreadEmails"].as_u64().unwrap() as usize, unread, "{id}");
        }
        assert!(inbox_unread(0) > 0);
        assert_eq!(mailboxes(0).iter().filter(|m| m["role"] == "inbox").count(), 1);
        // the other accounts have smaller trees of their own
        assert!(mailboxes(1).len() < boxes.len());
        assert!(mailboxes(1).iter().all(|m| m["id"].as_str().unwrap().starts_with("a1-")));
    }

    #[test]
    fn messages_are_newest_first_over_many_dates() {
        let inbox = inbox(0);
        let p = page(0, &inbox, 0, 1800, NOW, false);
        assert_eq!(p.emails.len(), 1800);
        assert_eq!(p.total, 1800);
        let times: Vec<i64> = p.emails.iter().map(|m| chrono::DateTime::parse_from_rfc3339(m["receivedAt"].as_str().unwrap()).unwrap().timestamp()).collect();
        assert!(times.windows(2).all(|w| w[0] > w[1]), "newest first, no two at one second");
        let days: std::collections::HashSet<i64> = times.iter().map(|t| (NOW - t) / 86_400).collect();
        assert!(days.contains(&0) && days.len() > 300, "today and many other days: {}", days.len());
        assert!((NOW - times.last().unwrap()) / 86_400 > 365, "the oldest is over a year old");
        // the same message every time it is asked for
        assert_eq!(message(0, &inbox, 7, NOW), p.emails[7]);
        assert_eq!(page(0, &inbox, 50, 50, NOW, false).emails[0], p.emails[50]);
        // a page past the end is short
        assert_eq!(page(0, &inbox, 1790, 50, NOW, false).emails.len(), 10);
    }

    #[test]
    fn messages_have_what_the_list_reads() {
        let m = message(0, &inbox(0), 3, NOW);
        for k in ["id", "threadId", "subject", "preview", "receivedAt"] { assert!(m[k].is_string(), "{k}"); }
        assert!(m["from"][0]["email"].as_str().unwrap().contains("example."));
        assert!(m["keywords"].is_object() && m["hasAttachment"].is_boolean());
        let sent = message(0, "a0-sent", 0, NOW);
        assert_eq!(sent["from"][0]["email"], "robin@example.com");
        assert_eq!(sent["keywords"]["$seen"], true);
        // everything is made up
        for k in 0..400 {
            let m = message(0, &inbox(0), k, NOW);
            let e = m["from"][0]["email"].as_str().unwrap();
            assert!(e.ends_with("example.com") || e.ends_with("example.org") || e.ends_with("example.net"), "{e}");
        }
    }

    #[test]
    fn a_message_opens_with_its_body_and_files() {
        let inbox = inbox(0);
        let (mut plain, mut html, mut files) = (0, 0, 0);
        for k in 0..60 {
            let id = format!("{inbox}-m{k}");
            let m = body(&id, NOW).unwrap();
            assert_eq!(m["id"], id.as_str());
            let (text, from_html) = crate::ui::reader_pane::body_of(&m);
            assert!(!text.is_empty() && !text.contains('<'), "{id}: {text}");
            if from_html { html += 1 } else { plain += 1 }
            if m["hasAttachment"] == true {
                files += 1;
                assert!(!m["attachments"].as_array().unwrap().is_empty());
            }
        }
        assert!(plain > 30 && html > 3 && files > 3, "{plain} {html} {files}");
        assert!(body("a0-inbox-m999999", NOW).is_none());
        assert!(body("nonsense", NOW).is_none());
        let long = long_message(100_000, NOW);
        assert!(crate::ui::reader_pane::body_of(&long).0.len() >= 100_000);
    }

    #[test]
    fn a_search_finds_across_the_folders_newest_first() {
        let hits = search(0, "test-login", "invoice", NOW, None);
        assert!(!hits.is_empty());
        let p = search_page(0, &hits, 0, 20, NOW, false);
        assert_eq!(p.total, hits.len());
        for m in &p.emails {
            let hay = format!("{} {} {} {}", m["subject"], m["preview"], m["from"][0]["name"], m["from"][0]["email"]).to_lowercase();
            assert!(hay.contains("invoice"), "{hay}");
        }
        let times: Vec<&str> = p.emails.iter().map(|m| m["receivedAt"].as_str().unwrap()).collect();
        assert!(times.windows(2).all(|w| w[0] >= w[1]));
        assert!(search(0, "test-login", "  ", NOW, None).is_empty());
        assert!(search(0, "test-login", "zzzz-nothing", NOW, None).is_empty());
    }

    #[test]
    fn wider_folder_search_leaves_other_folders_out() {
        let hits = search(0, "test-login", "is:anything", NOW, Some("a0-inbox"));
        for folder in ["a0-inbox", "a0-junk", "a0-trash"] {
            assert!(hits.iter().any(|(id, _)| id == folder), "{folder}");
        }
        assert!(hits.iter().all(|(id, _)| matches!(id.as_str(), "a0-inbox" | "a0-junk" | "a0-trash")));
    }
}
