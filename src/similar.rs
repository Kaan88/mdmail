//! "Also group similar emails from the same sender" (Settings > Message list, the approved
//! mockup `docs/mockups/fx-group-similar.html`, option A): separate notification mails with the
//! same sender and the same subject that sit next to each other in the list show as one row,
//! as Gmail folds them ("no.reply 3").
//!
//! This is a second, client-side fold over the rows the list already has (`mail::build_rows`,
//! after the server's conversations): nothing is stored, the groups are worked out from the
//! rows in the order shown each time the list changes. The rules, all here:
//!
//! - same sender address (case ignored; the display name is not compared) and the same subject
//!   after leading `Re:`, `Fwd:` and `Fw:` are removed, runs of white space collapsed and case
//!   ignored;
//! - only rows next to each other fold: an unrelated row between two matching ones splits them,
//!   a matching message arriving on top joins the group under it;
//! - only single-message rows join: a conversation with replies stays its own row and splits a
//!   group around it;
//! - members share the account and, in views that mix folders (All mail, unified inboxes), a
//!   folder that every member of the run is in; pinned rows and the unread-first section do not
//!   mix with the rest;
//! - only while the list is sorted by date and conversations are grouped (the switch is greyed
//!   while "Group messages by conversation" is off), never in search results, Drafts or Sent,
//!   and never for a draft or a message the user sent.
use serde_json::Value;
use std::ops::Range;

/// The switch's key (Settings > Message list > Display). On by default (the owner's choice).
pub const KEY: &str = "groupSimilarEmails";

/// What decides whether the list folds at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scope {
    /// The switch.
    pub switch_on: bool,
    /// "Group messages by conversation" (the list is collapsed by thread).
    pub conversations: bool,
    /// The list is ordered by date.
    pub date_sorted: bool,
    /// The list is a search's results.
    pub search: bool,
    /// The list is Drafts or Sent.
    pub drafts_or_sent: bool,
}

impl Scope {
    pub fn applies(self) -> bool {
        self.switch_on && self.conversations && self.date_sorted && !self.search && !self.drafts_or_sent
    }
}

/// What two neighbouring rows must share to fold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    /// Pinned rows and the unread-first section are each a zone of their own.
    pub zone: u8,
    /// The row's login and shared account (a unified list's rows carry it in their id).
    pub account: String,
    /// The folders the message is in (sorted), in a view over several folders: a run's members
    /// must all be in one of them (`runs`). None in a one-folder view (every row is in it).
    pub folders: Option<Vec<String>>,
    pub sender: String,
    pub subject: String,
}

impl Key {
    /// The same sender, subject, account and zone (the folders are the run's business).
    fn matches(&self, other: &Key) -> bool {
        self.zone == other.zone && self.account == other.account && self.sender == other.sender && self.subject == other.subject
    }
}

/// The subject as the fold compares it: leading `Re:`, `Fwd:` and `Fw:` (any number, any case,
/// spaces before the colon allowed) removed, white space collapsed, case ignored.
pub fn subject_key(subject: &str) -> String {
    let mut rest = subject.trim();
    'strip: loop {
        for prefix in ["re", "fwd", "fw"] {
            let Some(head) = rest.get(..prefix.len()) else { continue };
            if !head.eq_ignore_ascii_case(prefix) { continue; }
            if let Some(after) = rest[prefix.len()..].trim_start().strip_prefix(':') {
                rest = after.trim_start();
                continue 'strip;
            }
        }
        break;
    }
    rest.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// The sender as the fold compares it: the first From address, trimmed, case ignored.
pub fn sender_key(m: &Value) -> Option<String> {
    m["from"][0]["email"].as_str().map(str::trim).filter(|e| !e.is_empty()).map(str::to_lowercase)
}

/// The folders a message is in, sorted (`mailboxIds` with `true`).
pub fn folders_of(m: &Value) -> Vec<String> {
    let mut v: Vec<String> = m["mailboxIds"].as_object().into_iter().flatten()
        .filter(|(_, on)| **on == true).map(|(id, _)| id.clone()).collect();
    v.sort();
    v
}

/// One list row's key, or None when it cannot join a group: a conversation with replies
/// (`thread_size` is the whole conversation's size, more than one), a draft, a message the
/// user sent (`own`), or no sender address.
pub fn key(m: &Value, thread_size: usize, zone: u8, mixed_folders: bool, own: bool) -> Option<Key> {
    if thread_size > 1 || !crate::thread_rows::siblings(m).is_empty() { return None; }
    if own || m["keywords"]["$draft"] == true { return None; }
    let sender = sender_key(m)?;
    let id = m["id"].as_str().unwrap_or("");
    let account = crate::unified::parse_row(id).map(|(login, shared, _)| format!("{login}\u{1f}{}", shared.unwrap_or(""))).unwrap_or_default();
    Some(Key {
        zone,
        account,
        folders: mixed_folders.then(|| folders_of(m)),
        sender,
        subject: subject_key(m["subject"].as_str().unwrap_or("")),
    })
}

/// The list's rows split into runs, in order: a run of two or more is a group, every other row
/// is a run of one. Rows fold only with the row just before them (next to each other), and in a
/// view over several folders only while one folder holds every member of the run (Inbox, then
/// Inbox and Receipts, then Receipts: two runs, never one).
pub fn runs(keys: &[Option<Key>]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    // the folders every member of the current run is in (a mixed view)
    let mut common: Option<Vec<String>> = None;
    for (i, k) in keys.iter().enumerate() {
        let prev = if i > 0 { keys[i - 1].as_ref() } else { None };
        let joins = match (k, prev) {
            (Some(k), Some(p)) if k.matches(p) => match (&k.folders, &common) {
                (Some(f), Some(c)) => {
                    let shared: Vec<String> = c.iter().filter(|x| f.contains(x)).cloned().collect();
                    let ok = !shared.is_empty();
                    if ok { common = Some(shared); }
                    ok
                }
                _ => true,
            },
            _ => false,
        };
        match out.last_mut() {
            Some(run) if joins => run.end = i + 1,
            _ => {
                out.push(i..i + 1);
                common = k.as_ref().and_then(|k| k.folders.clone());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn m(id: &str, from: &str, subject: &str) -> Value {
        json!({"id": id, "threadId": id, "from": [{"email": from}], "subject": subject,
            "mailboxIds": {"inbox": true}, "keywords": {}})
    }

    fn keys(rows: &[Value]) -> Vec<Option<Key>> { rows.iter().map(|r| key(r, 1, 0, false, false)).collect() }

    fn shape(rows: &[Value]) -> Vec<usize> { runs(&keys(rows)).iter().map(|r| r.len()).collect() }

    #[test]
    fn the_subject_is_compared_without_reply_prefixes_extra_spaces_or_case() {
        assert_eq!(subject_key("Payment edited"), "payment edited");
        assert_eq!(subject_key("Re: PAYMENT  edited"), "payment edited");
        assert_eq!(subject_key("RE: Fwd: re:   Payment\tedited "), "payment edited");
        assert_eq!(subject_key("Fw : Payment edited"), "payment edited");
        assert_eq!(subject_key("FWD:Payment edited"), "payment edited");
        assert_ne!(subject_key("Payment edited again"), subject_key("Payment edited"));
        // only leading prefixes, and only with their colon
        assert_eq!(subject_key("Payment re: edited"), "payment re: edited");
        assert_eq!(subject_key("Review: notes"), "review: notes");
        assert_eq!(subject_key("Fwdx: a"), "fwdx: a");
        assert_eq!(subject_key("Ré: ünïcode"), "ré: ünïcode");
        assert_eq!(subject_key(""), "");
        // with nothing after the prefixes the subject is empty: such mails still fold by sender
        for empty in ["", "   ", "RE:", "Fwd: Re:"] { assert_eq!(subject_key(empty), "", "{empty:?}"); }
        let rows: Vec<Value> = ["", "Re:", "Fwd: Re:  "].iter().enumerate()
            .map(|(i, s)| m(&i.to_string(), "no.reply@pay.example.net", s)).collect();
        assert_eq!(shape(&rows), [3]);
    }

    #[test]
    fn the_sender_is_the_address_with_case_ignored_and_not_the_name() {
        let a = json!({"from": [{"name": "Pay", "email": " No.Reply@Pay.Example.net "}]});
        let b = json!({"from": [{"name": "Other name", "email": "no.reply@pay.example.net"}]});
        assert_eq!(sender_key(&a), sender_key(&b));
        assert_eq!(sender_key(&json!({"from": [{"name": "Nobody"}]})), None);
        assert!(key(&json!({"id": "x", "subject": "s"}), 1, 0, false, false).is_none(), "no sender, no group");
    }

    #[test]
    fn only_rows_next_to_each_other_fold() {
        let p = |id: &str| m(id, "no.reply@pay.example.net", "Payment edited");
        let o = |id: &str| m(id, "delia@example.org", "Invoice 20481");
        // case 1: next to each other, one group
        assert_eq!(shape(&[p("a"), p("b"), p("c")]), [3]);
        // case 2: an email in between splits the group
        assert_eq!(shape(&[p("a"), o("x"), p("b"), p("c")]), [1, 1, 2]);
        // case 3: a matching email arriving on top joins
        assert_eq!(shape(&[p("new"), p("a"), p("b"), p("c")]), [4]);
        // case 4: an unrelated email first, then another matching one: on its own
        assert_eq!(shape(&[p("new2"), o("x"), p("a"), p("b"), p("c")]), [1, 1, 3]);
        // case 5: the email in between gone, the halves join (nothing is stored)
        assert_eq!(shape(&[p("a"), p("b"), p("c")]), [3]);
        // case 6: "Re:" counts as the same subject, "again" does not
        let rows = [m("a", "no.reply@pay.example.net", "Re: PAYMENT  edited"), p("b"),
            m("c", "no.reply@pay.example.net", "Payment edited again"), p("d")];
        assert_eq!(shape(&rows), [2, 1, 1]);
        // a different sender with the same subject is another row
        assert_eq!(shape(&[p("a"), m("b", "billing@example.net", "Payment edited")]), [1, 1]);
        assert!(runs(&[]).is_empty());
    }

    #[test]
    fn a_conversation_with_replies_splits_a_group_and_never_joins() {
        let p = |id: &str| m(id, "no.reply@pay.example.net", "Payment edited");
        let rows = [p("a"), p("b"), p("conv"), p("c"), p("d")];
        let mut ks = keys(&rows);
        // the server's thread has three messages: a conversation row
        ks[2] = key(&rows[2], 3, 0, false, false);
        assert!(ks[2].is_none());
        assert_eq!(runs(&ks).iter().map(|r| r.len()).collect::<Vec<_>>(), [2, 1, 2]);
        // a row holding its replies (client-side conversation members) cannot join either
        let mut with_reply = p("e");
        crate::thread_rows::attach(&mut with_reply, vec![p("e2")], "me@example.com");
        assert!(key(&with_reply, 1, 0, false, false).is_none());
        // a draft or a message the user sent never joins
        let mut draft = p("f");
        draft["keywords"]["$draft"] = json!(true);
        assert!(key(&draft, 1, 0, false, false).is_none());
        assert!(key(&p("g"), 1, 0, false, true).is_none());
    }

    #[test]
    fn accounts_folders_and_zones_keep_groups_apart() {
        let p = |id: &str| m(id, "no.reply@pay.example.net", "Payment edited");
        // the same address in two accounts of a unified list: two groups, side by side
        let acct = |login: &str, n: &str| p(&crate::unified::row_id(login, None, n));
        let rows = [acct("personal", "1"), acct("personal", "2"), acct("work", "1"), acct("work", "2")];
        assert_eq!(shape(&rows), [2, 2]);
        // in a view that mixes folders, members share the folder
        let mut archived = p("b");
        archived["mailboxIds"] = json!({"archive": true});
        let mixed = |rows: &[Value]| runs(&rows.iter().map(|r| key(r, 1, 0, true, false)).collect::<Vec<_>>()).len();
        assert_eq!(mixed(&[p("a"), archived.clone(), p("c")]), 3);
        assert_eq!(mixed(&[p("a"), p("c")]), 1);
        // in a one-folder view the folder is the view's: not compared
        assert_eq!(shape(&[p("a"), archived.clone()]), [2]);
        // a run needs one folder that all its members are in, not the same folders: Inbox, then
        // Inbox and Receipts fold; Receipts after them does not join (no folder holds all three)
        let mut both = p("ab");
        both["mailboxIds"] = json!({"inbox": true, "receipts": true});
        let mut receipts = p("b");
        receipts["mailboxIds"] = json!({"receipts": true});
        let sizes = |rows: &[Value]| runs(&rows.iter().map(|r| key(r, 1, 0, true, false)).collect::<Vec<_>>()).iter().map(|r| r.len()).collect::<Vec<_>>();
        assert_eq!(sizes(&[p("a"), both.clone(), receipts.clone()]), [2, 1]);
        assert_eq!(sizes(&[receipts.clone(), both.clone(), p("a")]), [2, 1]);
        assert_eq!(sizes(&[both.clone(), p("a"), p("c")]), [3], "Inbox holds all three");
        assert_eq!(sizes(&[p("a"), archived, both]), [1, 1, 1]);
        // a pinned row (or the unread-first section) is a zone of its own
        let ks = vec![key(&p("a"), 1, 1, false, false), key(&p("b"), 1, 0, false, false), key(&p("c"), 1, 0, false, false)];
        assert_eq!(runs(&ks).iter().map(|r| r.len()).collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn the_fold_applies_only_with_the_switch_conversations_and_the_date_order_outside_search_drafts_and_sent() {
        let on = Scope { switch_on: true, conversations: true, date_sorted: true, search: false, drafts_or_sent: false };
        assert!(on.applies());
        assert!(!Scope { switch_on: false, ..on }.applies(), "the switch off");
        assert!(!Scope { conversations: false, ..on }.applies(), "greyed while conversations are off");
        assert!(!Scope { date_sorted: false, ..on }.applies(), "only while sorted by date");
        assert!(!Scope { search: true, ..on }.applies(), "never in search results");
        assert!(!Scope { drafts_or_sent: true, ..on }.applies(), "never in Drafts or Sent");
    }
}
