//! Smart completion in the composer's body:
//! a faint suggestion after the caret ("ghost text") that Tab takes.
//!
//! - Greeting: on the body's first non-empty line, a greeting word ("Hi", "Hel", "Good m",
//!   "Merhaba", "Sayın", ...) is completed with the names of the people in To and a comma: one
//!   recipient "Hi Anna,", two "Hi Anna and Ben,", three or more or a list address "Hi all,".
//!   Names come from the address book first, then the display name ("Last, First", titles,
//!   all-caps names), then an address that clearly holds a first name (`anna@`, `anna.smith@`).
//!   "Dear" and "Sayın" mirror a formal original ("Dear Mr Smith") with the title and surname.
//! - Sign-off: on a later line, a closing ("Ki", "Best", "Saygılarımla", ...) is completed with
//!   its comma and the sender's name on the next line; no name when the sender's signature below
//!   already holds it. First name only when the user signs so in the mail they sent.
//! - Phrases: frequently used sentence starts and short replies complete a typed prefix.
//!   Frequency and vocabulary shared with the original message rank matching completions.
//! - Style: sent messages teach counts, stored in `compose-style.json`. Opened Sent bodies
//!   can raise the stored counts to the frequencies observed in this session.
//!
//! Everything is local and deterministic: no service, no network. The pure parts take an
//! [`Input`] and a [`Style`], so the rules are unit tested here; `ui/composer.rs` draws the
//! suggestion and the window's keys take it (Tab, Right at the end of the line) or drop it (Esc,
//! anything else typed, a caret move).
// ime: its text areas only measure the body, they are never shown or typed in
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Arc, Mutex};
use unicode_segmentation::UnicodeSegmentation;

/// Settings > Composing > Writing: "Suggest text as you type" (on by default).
pub const PREF: &str = "smartGreetingsEnabled";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Greeting, Closing, Phrase, Reply }

/// A suggestion at the caret: what Tab inserts, for the text it was made for.
#[derive(Clone, Debug, PartialEq)]
pub struct Ghost {
    /// The caret (a byte offset) it was made at.
    pub at: usize,
    /// The text's length then: an edit anywhere makes it stale.
    pub len: usize,
    /// What goes in at the caret; may hold a line break (the sign-off's name line).
    pub insert: String,
    /// The line as it reads with the suggestion taken ("Kind regards, Robin").
    pub full: String,
    pub kind: Kind,
    /// [`context_key`] of what it was made from (To, the sender, the whole text): a change to
    /// any of them, also one that keeps the text's length, makes it stale.
    pub key: u64,
}

/// A hash of what a suggestion depends on: the recipients, the sender and the text.
pub fn context_key(to: &str, sender: &str, text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (to, sender, text).hash(&mut h);
    h.finish()
}

impl Ghost {
    /// Whether it still belongs to the text, caret, recipients and sender now (`key`:
    /// [`context_key`] of them).
    pub fn current(&self, text: &str, caret: usize, selection: bool, key: u64) -> bool {
        !selection && caret == self.at && text.len() == self.len && key == self.key
    }

    /// What a screen reader should say about it.
    pub fn announce(&self) -> String {
        format!("Suggestion: {}, Tab to accept", self.full.trim().replace('\n', " ").trim_end_matches(','))
    }
}

/// A key the suggestion answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key { Tab, Right, Escape, Other }

/// What a key does to the suggestion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAct {
    /// Insert it (the key is used up).
    Take,
    /// Drop it (the key is used up).
    Drop,
    /// The key goes on to the text or the focus order as usual.
    Pass,
}

/// The keys of a suggestion: Tab, or Right (it shows only at the end of the line), takes the one
/// shown; Escape drops it. With none shown, or with Shift (Shift+Tab goes back, Shift+Right
/// selects), every key passes: Tab moves the focus as always.
pub fn key_act(shown: bool, key: Key, shift: bool) -> KeyAct {
    if !shown || shift { return KeyAct::Pass; }
    match key {
        Key::Tab | Key::Right => KeyAct::Take,
        Key::Escape => KeyAct::Drop,
        Key::Other => KeyAct::Pass,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lang { En, Tr }

struct Greeting { word: &'static str, lang: Lang, formal: bool }

/// The greetings, in the order they rank with no style learned yet.
const GREETINGS: &[Greeting] = &[
    Greeting { word: "Hi", lang: Lang::En, formal: false },
    Greeting { word: "Hello", lang: Lang::En, formal: false },
    Greeting { word: "Hey", lang: Lang::En, formal: false },
    Greeting { word: "Dear", lang: Lang::En, formal: false },
    Greeting { word: "Good morning", lang: Lang::En, formal: false },
    Greeting { word: "Good afternoon", lang: Lang::En, formal: false },
    Greeting { word: "Good evening", lang: Lang::En, formal: false },
    Greeting { word: "Merhaba", lang: Lang::Tr, formal: false },
    Greeting { word: "Selam", lang: Lang::Tr, formal: false },
    Greeting { word: "Sayın", lang: Lang::Tr, formal: true },
];

/// The closings and how many letters must be typed before each is offered (common sentence
/// starts such as "The" or "Check" need more), in the order they rank with no style learned.
const CLOSINGS: &[(&str, usize)] = &[
    ("Kind regards", 2),
    ("Best regards", 3),
    ("Best", 3),
    ("Best wishes", 6),
    ("Regards", 3),
    ("Warm regards", 3),
    ("Thanks", 4),
    ("Thank you", 4),
    ("Many thanks", 4),
    ("Cheers", 4),
    ("Sincerely", 3),
    ("Yours sincerely", 4),
    ("Saygılarımla", 3),
    ("Teşekkürler", 3),
    ("Teşekkür ederim", 10),
    ("İyi çalışmalar", 3),
    ("İyi günler", 5),
    ("Sevgiler", 3),
    ("Selamlar", 5),
];

/// Address names that are a role, not a person (no name is taken from them).
const ROLE_WORDS: &[&str] = &[
    "info", "support", "sales", "admin", "office", "contact", "hello", "help", "billing", "accounts",
    "hr", "jobs", "careers", "marketing", "press", "news", "newsletter", "noreply", "no-reply",
    "donotreply", "notifications", "notification", "security", "legal", "finance", "enquiries",
    "inquiries", "reception", "service", "customerservice", "feedback", "webmaster", "postmaster",
    "hostmaster", "abuse", "root", "mailer-daemon", "desk", "digest", "alerts", "bilgi", "destek",
    "satis", "muhasebe", "iletisim", "the", "inc", "ltd", "llc", "gmbh", "mail", "bot",
];

/// Address names (or parts of them) that are a list or a group of people: "Hi all,".
const LIST_WORDS: &[&str] = &[
    "all", "everyone", "team", "staff", "list", "lists", "group", "members", "board", "committee",
    "announce", "discuss", "users", "devs", "engineering", "herkes", "ekip", "people",
];

/// Titles before a name: dropped for a first name, kept for a formal greeting.
const TITLES: &[&str] = &[
    "dr", "mr", "mrs", "ms", "miss", "mx", "prof", "professor", "sir", "dame", "herr", "frau",
    "mme", "mlle", "sr", "sra", "dott", "doç", "doc", "av", "op", "ing", "dipl", "rev",
];

/// Suffixes after a name ("Smith, PhD" is not "PhD Smith").
const SUFFIXES: &[&str] = &["jr", "sr", "ii", "iii", "phd", "md", "msc", "mba", "esq", "cpa"];

/// First names common enough that a bare address (`anna@`) is taken as one; anything else
/// without a separator (`asmith@`, `jdoe@`) gives no name.
const FIRST_NAMES: &[&str] = &[
    "aaron", "adam", "ada", "adrian", "ahmet", "aisha", "alan", "albert", "alex", "alexander", "alexandra", "ali", "alice",
    "alicia", "amanda", "amelia", "amy", "ana", "andrea", "andreas", "andrew", "angela", "anna", "anne", "anton", "antonio",
    "arthur", "ayse", "aylin", "barbara", "ben", "benjamin", "bob", "brian", "burak", "can", "carl", "carla", "carlos",
    "caroline", "charles", "charlie", "charlotte", "chris", "christian", "christina", "christine", "claire", "clara",
    "daniel", "david", "deniz", "diana", "elena", "elif", "elio", "elizabeth", "ella", "emily", "emma", "emre", "eric",
    "erik", "eva", "fatma", "felix", "frank", "george", "giulia", "grace", "hana", "hannah", "hans", "harry", "hasan",
    "helen", "henry", "huseyin", "ian", "irem", "isabel", "jack", "jacob", "jakob", "james", "jan", "jane", "jason",
    "jean", "jennifer", "jessica", "jim", "joe", "johan", "johanna", "john", "jonas", "jose", "joseph", "julia", "julian",
    "julie", "karen", "kate", "katie", "kemal", "kevin", "laura", "lea", "leo", "linda", "lisa", "lucas", "lucy",
    "luis", "luke", "maria", "marie", "mark", "markus", "martin", "mary", "matt", "matthew", "max", "mehmet", "merve",
    "mia", "michael", "michelle", "mike", "mustafa", "nadia", "natalie", "nick", "nina", "noah", "noor", "olivia",
    "oliver", "omer", "oscar", "pablo", "paul", "peter", "philip", "pierre", "rachel", "rebecca", "richard", "robert",
    "robin", "rosa", "ruth", "ryan", "sam", "samuel", "sara", "sarah", "selin", "simon", "sofia", "sophie", "stefan",
    "steve", "susan", "thomas", "tim", "tom", "victoria", "william", "yusuf", "zeynep", "zoe",
];

/// One character folded for comparing: lower case, and the Turkish i's (İ, I, ı) as `i`, so
/// "SAYIN", "sayin" and "Sayın" match.
fn fc(c: char) -> char {
    match c {
        'İ' | 'I' | 'ı' => 'i',
        _ => c.to_lowercase().next().unwrap_or(c),
    }
}

/// A string folded as [`fc`].
pub fn fold(s: &str) -> String { s.chars().map(fc).collect() }

fn fold_eq(a: &str, b: &str) -> bool { a.chars().map(fc).eq(b.chars().map(fc)) }

/// When `typed` is (folded) a prefix of `target`: how many of `target`'s characters it covers.
fn prefix_chars(typed: &str, target: &str) -> Option<usize> {
    let mut t = target.chars();
    let mut n = 0;
    for c in typed.chars() {
        if fc(t.next()?) != fc(c) { return None; }
        n += 1;
    }
    Some(n)
}

fn rest_after(target: &str, n: usize) -> &str {
    target.char_indices().nth(n).map_or("", |(i, _)| &target[i..])
}

/// `name` in title case when it was all capitals or all lower case ("ANNA" "anna" -> "Anna",
/// "ANNE-MARIE" -> "Anne-Marie", "İREM" -> "İrem"); a mixed-case name ("McKay") stays.
pub fn title_case(name: &str) -> String {
    let letters: Vec<char> = name.chars().filter(|c| c.is_alphabetic()).collect();
    let upper = letters.iter().all(|c| !c.is_lowercase());
    let lower = letters.iter().all(|c| !c.is_uppercase());
    if letters.is_empty() || !(upper || lower) { return name.to_string(); }
    // a Turkish capital I is dotless (Irmak); a name with İ, Ş or Ğ is Turkish
    let turkish = name.contains(['İ', 'Ş', 'Ğ']);
    let mut out = String::with_capacity(name.len());
    let mut start = true;
    for c in name.chars() {
        if start && c.is_alphabetic() {
            match c {
                'i' if turkish => out.push('İ'),
                'ı' => out.push('I'),
                _ => out.extend(c.to_uppercase()),
            }
            start = false;
        } else if c.is_alphabetic() {
            match c {
                'İ' => out.push('i'),
                'I' if turkish => out.push('ı'),
                _ => out.extend(c.to_lowercase()),
            }
        } else {
            out.push(c);
            start = matches!(c, '-' | '\'' | ' ' | '\u{2019}');
        }
    }
    out
}

/// The longest part of a name a suggestion says, in characters.
pub const NAME_MAX: usize = 64;

/// Invisible characters that can reorder or hide text (bidi overrides and isolates, zero-width
/// characters, the soft hyphen, tag characters): a name never carries them into the message.
fn invisible(c: char) -> bool {
    matches!(c, '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}'
        | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}'
        | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFFB}' | '\u{E0000}'..='\u{E0FFF}')
}

/// A display name with invisible and control characters gone (controls become spaces), held to
/// a sane length before it is taken apart.
pub fn clean_name(s: &str) -> String {
    let t: String = s.chars().filter(|c| !invisible(*c)).map(|c| if c.is_control() { ' ' } else { c }).take(4 * NAME_MAX).collect();
    t.trim().to_string()
}

fn cap(s: &str) -> String { s.chars().take(NAME_MAX).collect::<String>().trim_end().to_string() }

/// A person's name taken apart.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Name {
    pub title: Option<String>,
    pub first: Option<String>,
    pub last: Option<String>,
}

fn bare_word(t: &str) -> String { fold(t.trim_matches(|c: char| c == '.' || c == ',')) }

/// Takes a display name apart: "Anna Smith", "Smith, Anna", "Dr. Anna Smith", "ANNA SMITH",
/// "Anna Smith (ACME)", "Anna Smith | ACME". `None` for an address, a role or a company name
/// ("Support desk", "The Example Digest").
pub fn parse_name(display: &str) -> Option<Name> {
    let mut s = crate::recipients::unquote_name(&clean_name(display));
    // a company or a note after the name
    for cut in [" | ", " - ", " / ", " via ", " – ", " — "] {
        if let Some(i) = s.find(cut) { s.truncate(i); }
    }
    while let (Some(a), Some(b)) = (s.find(['(', '[']), s.rfind([')', ']'])) {
        if b < a { break; }
        s.replace_range(a..=b, " ");
    }
    let s = s.trim();
    if s.is_empty() || s.contains('@') || s.chars().any(|c| c.is_ascii_digit()) { return None; }
    // "Last, First", unless what follows the comma is a suffix ("Smith, PhD")
    let (head, tail) = match s.split_once(',') {
        Some((a, b)) if !b.trim().is_empty() && !b.split_whitespace().all(|w| SUFFIXES.contains(&bare_word(w).as_str())) => (b.trim(), Some(a.trim())),
        Some((a, _)) => (a.trim(), None),
        None => (s, None),
    };
    let mut toks: Vec<&str> = head.split_whitespace().collect();
    let mut title = None;
    while toks.first().is_some_and(|t| TITLES.contains(&bare_word(t).as_str())) {
        let t = toks.remove(0);
        title = Some(title.map_or(t.to_string(), |x: String| format!("{x} {t}")));
    }
    while toks.len() > 1 && toks.last().is_some_and(|t| SUFFIXES.contains(&bare_word(t).as_str())) { toks.pop(); }
    let all_words: Vec<String> = toks.iter().chain(tail.iter()).map(|t| bare_word(t)).collect();
    if all_words.iter().any(|w| ROLE_WORDS.contains(&w.as_str()) || LIST_WORDS.contains(&w.as_str())) { return None; }
    let last = match tail {
        Some(t) => Some(t.to_string()),
        None if toks.len() > 1 => Some(toks[1..].join(" ")),
        None => None,
    };
    let first = toks.first().map(|t| t.trim_end_matches(['.', ','])).filter(|t| t.chars().filter(|c| c.is_alphabetic()).count() > 1).map(title_case).map(|f| cap(&f));
    let last = last.map(|l| cap(&l.split_whitespace().map(title_case).collect::<Vec<_>>().join(" "))).filter(|l| !l.is_empty());
    let title = title.map(|t| cap(&t));
    if first.is_none() && last.is_none() { return None; }
    if first.is_none() && title.is_none() && tail.is_none() && toks.len() < 2 { return None; }
    Some(Name { title, first, last })
}

fn local_part(email: &str) -> String {
    let l = email.rsplit_once('@').map_or(email, |x| x.0);
    fold(l.split('+').next().unwrap_or(l))
}

/// The first name an address clearly holds: `anna@`, `anna.smith@`, `anna_smith@` (not
/// `j.smith@`, `asmith@`, `info@`).
pub fn first_from_address(email: &str) -> Option<String> {
    let local = local_part(email);
    let pieces: Vec<&str> = local.split(['.', '_', '-']).filter(|p| !p.is_empty()).collect();
    let first = *pieces.first()?;
    let ok_letters = first.chars().all(|c| c.is_ascii_alphabetic()) && first.chars().count() >= 2;
    if !ok_letters || ROLE_WORDS.contains(&first) || LIST_WORDS.contains(&first) { return None; }
    let named = if pieces.len() >= 2 {
        first.chars().any(|c| "aeiouy".contains(c)) && pieces[1].chars().count() >= 2
    } else {
        FIRST_NAMES.contains(&first)
    };
    named.then(|| title_case(first))
}

/// Whether an address is a mailing list or a group of people ("team@", "dev-list@", "all-staff@").
pub fn is_list_address(email: &str) -> bool {
    let local = local_part(email);
    if LIST_WORDS.contains(&local.as_str()) { return true; }
    local.split(['.', '_', '-']).any(|p| LIST_WORDS.contains(&p) || p == "l")
}

/// Who a greeting is for.
#[derive(Clone, Debug, PartialEq)]
pub enum Who {
    /// No name to offer.
    Nobody,
    /// A list address, a contact group, or three people or more.
    All,
    People(Vec<Name>),
}

/// The people of `to` (a comma list, groups in group syntax) for a greeting, with names from
/// `contacts` (name, address) first. The user's own addresses (`own`, including their other
/// addresses and the sender) are excluded, as in Reply all.
pub fn who(to: &str, contacts: &[(String, String)], own: &[String]) -> Who {
    let mine = |e: &str| own.iter().any(|o| o.trim().eq_ignore_ascii_case(e.trim()));
    let list = crate::recipients::parse_list(to);
    let list: Vec<_> = list.into_iter().filter(|r| r.group.is_some() || (!r.email.trim().is_empty() && !mine(&r.email))).collect();
    if list.is_empty() { return Who::Nobody; }
    if list.iter().any(|r| r.group.is_some() || is_list_address(&r.email)) || list.len() >= 3 { return Who::All; }
    let mut people = vec![];
    for r in &list {
        let email = r.email.trim();
        let book = contacts.iter().find(|c| c.1.eq_ignore_ascii_case(email)).and_then(|c| parse_name(&c.0)).filter(|n| n.first.is_some());
        let shown = parse_name(&r.name).filter(|n| n.first.is_some() || n.title.is_some());
        let name = book.or(shown).or_else(|| first_from_address(email).map(|f| Name { first: Some(f), ..Name::default() }));
        match name {
            Some(n) => people.push(n),
            None => return Who::Nobody,
        }
    }
    Who::People(people)
}

/// Whether the original being answered greets formally: "Dear Mr Smith", "Dear Dr. Ito",
/// "Dear Anna Smith", "Sayın Ahmet Bey".
pub fn formal_original(original: &str) -> bool {
    let Some(line) = original.lines().map(|l| l.trim_start_matches(['>', ' '])).find(|l| !l.trim().is_empty()) else { return false };
    let f = fold(line.trim());
    let rest = if let Some(r) = f.strip_prefix("dear ") { r } else if let Some(r) = f.strip_prefix("sayin ") { r } else { return false };
    let rest = rest.trim_end_matches([',', ':', '!', ' ']);
    let words: Vec<&str> = rest.split_whitespace().collect();
    let Some(w0) = words.first() else { return false };
    if TITLES.contains(&bare_word(w0).as_str()) || ["madam", "sir/madam", "sirs"].contains(w0) { return true; }
    if words.last().is_some_and(|w| ["bey", "hanım", "hanim"].contains(&fold(w).as_str())) { return true; }
    // two capitalised words: a full name
    let orig_words: Vec<&str> = line.trim().split_whitespace().skip(1).collect();
    orig_words.len() >= 2 && orig_words.iter().take(2).all(|w| w.chars().next().is_some_and(char::is_uppercase))
}

/// The names a greeting says: "Anna", "Anna and Ben", "all"; formal: "Dr. Ito", "Anna Smith".
fn names_text(g: &Greeting, who: &Who, formal: bool) -> Option<String> {
    let (and, all) = match (g.lang, g.formal) {
        (Lang::Tr, true) => (" ve ", "Yetkili"),
        (Lang::Tr, false) => (" ve ", "herkese"),
        (Lang::En, _) => (" and ", "all"),
    };
    match who {
        Who::Nobody => None,
        Who::All => Some(all.to_string()),
        Who::People(ps) => {
            let mut names = vec![];
            for n in ps {
                let s = if formal || g.formal {
                    match (&n.title, &n.first, &n.last) {
                        (Some(t), _, Some(l)) if !g.formal => format!("{t} {l}"),
                        (t, Some(f), Some(l)) if g.formal => t.as_ref().map_or(format!("{f} {l}"), |t| format!("{t} {f} {l}")),
                        (_, Some(f), Some(l)) => format!("{f} {l}"),
                        (_, Some(f), None) => f.clone(),
                        (Some(t), None, Some(l)) => format!("{t} {l}"),
                        _ => return None,
                    }
                } else {
                    n.first.clone()?
                };
                names.push(s);
            }
            Some(names.join(and))
        }
    }
}

const PHRASE_LIMIT: usize = 512;
const REPLY_LIMIT: usize = 128;
const CANDIDATE_LIMIT: usize = 4096;
const CANDIDATES_FILE: &str = "compose-candidates.json";
const MAX_COMPLETION_BYTES: usize = 160;
const MIN_USES: u32 = 3;
const LEARNING_BYTES: usize = 16 * 1024;

/// How often the user wrote each greeting, closing, phrase and short reply, and how they sign.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    pub greet: BTreeMap<String, u32>,
    pub close: BTreeMap<String, u32>,
    /// Sign-offs followed by the first name only, and by the full name.
    pub sign_first: u32,
    pub sign_full: u32,
    phrases: Arc<BTreeMap<String, u32>>,
    replies: Arc<BTreeMap<String, u32>>,
}

/// What one message says about the style.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Obs {
    pub greet: Option<&'static str>,
    pub close: Option<&'static str>,
    pub first_only: Option<bool>,
    phrases: BTreeSet<String>,
    reply: Option<String>,
}

/// Keep the most frequent entries, breaking ties deterministically. Leave room for new entries
/// when learning fills a table so a new expression can accumulate counts.
pub(crate) fn retain_frequent(counts: &mut BTreeMap<String, u32>, limit: usize, learning: bool) {
    if counts.len() <= limit { return; }
    let mut ranked: Vec<_> = std::mem::take(counts).into_iter().collect();
    ranked.sort_unstable_by(|a, b| (Reverse(a.1), &a.0).cmp(&(Reverse(b.1), &b.0)));
    ranked.truncate(if learning { limit * 3 / 4 } else { limit });
    counts.extend(ranked);
}

/// Give new promotions some room while ranking the rest by their updated counts.
fn retain_promotions(counts: &mut BTreeMap<String, u32>, limit: usize, observed: &BTreeMap<String, u32>, promoted: &BTreeSet<String>) {
    if counts.len() <= limit { return; }
    let mut ranked: Vec<_> = std::mem::take(counts).into_iter().collect();
    ranked.sort_unstable_by(|a, b| {
        (Reverse(a.1), !observed.contains_key(&a.0), &a.0).cmp(&(Reverse(b.1), !observed.contains_key(&b.0), &b.0))
    });
    let mut reserved = promoted.len().min(limit / 4);
    let mut open = limit - reserved;
    counts.extend(ranked.into_iter().filter(|(text, _)| {
        if reserved > 0 && promoted.contains(text) {
            reserved -= 1;
            true
        } else if open > 0 {
            open -= 1;
            true
        } else {
            false
        }
    }));
}

impl Style {
    /// Counted with the counts kept small: the recent style wins over an old one.
    pub fn add(&mut self, o: &Obs) {
        self.add_batch([o]);
    }

    fn add_batch<'a>(&mut self, observations: impl IntoIterator<Item = &'a Obs>) {
        for o in observations {
            self.add_conventions(o);
            for phrase in &o.phrases {
                let phrases = Arc::make_mut(&mut self.phrases);
                let count = phrases.entry(phrase.clone()).or_default();
                *count = count.saturating_add(1);
            }
            if let Some(reply) = &o.reply {
                let count = Arc::make_mut(&mut self.replies).entry(reply.clone()).or_default();
                *count = count.saturating_add(1);
            }
        }
        retain_frequent(Arc::make_mut(&mut self.phrases), PHRASE_LIMIT, true);
        retain_frequent(Arc::make_mut(&mut self.replies), REPLY_LIMIT, true);
    }

    fn add_conventions(&mut self, o: &Obs) {
        if let Some(g) = o.greet { *self.greet.entry(g.to_string()).or_default() += 1; }
        if let Some(c) = o.close { *self.close.entry(c.to_string()).or_default() += 1; }
        match o.first_only { Some(true) => self.sign_first += 1, Some(false) => self.sign_full += 1, None => {} }
        self.decay();
    }

    /// Past 400 counts in all, every count is halved (until under): the recent style wins.
    fn decay(&mut self) {
        while self.greet.values().chain(self.close.values()).map(|&n| u64::from(n)).sum::<u64>()
            + u64::from(self.sign_first) + u64::from(self.sign_full) > 400 {
            for v in self.greet.values_mut().chain(self.close.values_mut()) { *v /= 2; }
            self.sign_first /= 2;
            self.sign_full /= 2;
            self.greet.retain(|_, v| *v > 0);
            self.close.retain(|_, v| *v > 0);
        }
    }

    pub fn merged(&self, other: &Style) -> Style {
        let mut s = self.clone();
        for (k, v) in &other.greet { *s.greet.entry(k.clone()).or_default() += v; }
        for (k, v) in &other.close { *s.close.entry(k.clone()).or_default() += v; }
        s.sign_first += other.sign_first;
        s.sign_full += other.sign_full;
        s.decay();
        s
    }

    /// The user signs with the first name only more often than with the full name.
    pub fn first_only(&self) -> bool { self.sign_first > self.sign_full }

    pub fn to_json(&self) -> Value {
        json!({"greet": self.greet, "close": self.close, "signFirst": self.sign_first,
            "signFull": self.sign_full, "phrases": &*self.phrases, "replies": &*self.replies})
    }

    pub fn from_json(v: &Value) -> Style {
        let map = |k: &str| -> BTreeMap<String, u32> {
            v[k].as_object().map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), u32::try_from(v.as_u64()?).ok()?))).collect()).unwrap_or_default()
        };
        let n = |k: &str| v[k].as_u64().and_then(|x| u32::try_from(x).ok()).unwrap_or(0);
        let completion_map = |key, limit| {
            let mut counts = map(key);
            counts.retain(|phrase, count| *count > 0 && completion_text(phrase));
            retain_frequent(&mut counts, limit, false);
            Arc::new(counts)
        };
        let mut style = Style { greet: map("greet"), close: map("close"), sign_first: n("signFirst"),
            sign_full: n("signFull"), phrases: completion_map("phrases", PHRASE_LIMIT),
            replies: completion_map("replies", REPLY_LIMIT) };
        style.greet.retain(|word, _| GREETINGS.iter().any(|g| g.word == word));
        style.close.retain(|word, _| CLOSINGS.iter().any(|c| c.0 == word));
        style.decay();
        style
    }
}

/// Bound work on quoted originals and on long sent bodies without splitting a UTF-8 character.
pub(crate) fn learning_sample(text: &str) -> &str {
    &text[..text.floor_char_boundary(LEARNING_BYTES.min(text.len()))]
}

fn completion_text(text: &str) -> bool {
    (3..=MAX_COMPLETION_BYTES).contains(&text.len()) && text.chars().any(char::is_alphabetic) && safe_completion(text)
}

fn safe_completion(text: &str) -> bool {
    static STREET: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(?:street|st|avenue|ave|road|rd|boulevard|blvd|lane|ln|drive|court|ct|terrace|place|way|parkway|pkwy|highway|hwy|suite|strasse|straße|rue|calle|cadde|caddesi|sokak|sokağı|mahallesi|bulvarı)\b").unwrap()
    });
    !text.contains(['@', '<', '>', '\\']) && !text.contains("://") && !text.contains("www.")
        && !text.chars().any(|c| c.is_control() || c.is_numeric() || invisible(c)) && !STREET.is_match(text)
}

pub(crate) fn completion_key(kind: &str, text: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let mut hash = Sha256::new();
    hash.update(kind.as_bytes());
    hash.update([0]);
    hash.update(text.as_bytes());
    let mut key = String::with_capacity(64);
    for byte in hash.finalize() { let _ = write!(key, "{byte:02x}"); }
    key
}

/// The two bounded tables that may leave the device through the compose sync section.
pub(crate) fn promoted_completions(value: &Value) -> Value {
    let mut style = Style::from_json(value);
    Arc::make_mut(&mut style.phrases).retain(|_, count| *count >= MIN_USES);
    Arc::make_mut(&mut style.replies).retain(|_, count| *count >= MIN_USES);
    json!({"phrases": &*style.phrases, "replies": &*style.replies})
}

fn observe_completions(lines: &[&str], obs: &mut Obs) {
    for line in lines {
        for sentence in line.unicode_sentences() {
            let sentence = sentence.split_whitespace().collect::<Vec<_>>().join(" ");
            if !safe_completion(&sentence) { continue; }
            let words: Vec<_> = sentence.split(' ').collect();
            if words.len() <= 12 && completion_text(&sentence) {
                obs.phrases.insert(sentence.clone());
            }
            for n in 3..=words.len().min(6) {
                let prefix = words[..n].join(" ");
                if completion_text(&prefix) { obs.phrases.insert(prefix); }
            }
        }
    }
    let reply = lines.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
    if reply.split_whitespace().count() <= 18 && completion_text(&reply) {
        obs.reply = Some(reply);
    }
}

/// The user's own part of a sent text: up to the quote, its attribution, a forward's header or
/// the signature separator.
pub(crate) fn own_part(text: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut lines = text.lines();
    while let Some(l) = lines.next() {
        let header = |line: &str| line.split_once(':').map_or(String::new(), |(key, _)| key.trim().to_ascii_lowercase());
        let key = header(l);
        let header_group = matches!(key.as_str(), "from" | "sent") && lines.clone()
            .find(|line| !line.trim().is_empty()).is_some_and(|line| {
                let next = header(line);
                next != key && matches!(next.as_str(), "from" | "sent" | "date" | "to" | "cc" | "subject")
            });
        if own_boundary(l) || header_group { break; }
        out.push(l);
    }
    out
}

fn own_boundary(line: &str) -> bool {
    let text = line.trim();
    if text.starts_with('>') || text == "--" || crate::rte::html::is_attribution(text) { return true; }
    let header = fold(text.trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '—' | '–' | '_' | ':' | '.')));
    ["original message", "forwarded message", "begin forwarded message", "iletilen mesaj", "iletilen ileti",
        "yönlendirilen ileti", "orijinal ileti", "orijinal mesaj", "message transféré", "message d'origine",
        "weitergeleitete nachricht", "ursprüngliche nachricht", "mensaje reenviado", "mensaje original",
        "messaggio inoltrato", "messaggio originale", "mensagem encaminhada", "mensagem original"]
        .contains(&header.as_str())
}

/// Use the editor's block boundaries before flattening the owner's text.
pub(crate) fn written_doc(doc: &crate::rte::model::Doc) -> String {
    use crate::rte::model::Kind;
    let island = crate::rte::quote::island_start(doc);
    let mut blocks = Vec::new();
    let mut in_quote_lead = false;
    for (i, block) in doc.blocks.iter().enumerate() {
        if island == Some(i) { in_quote_lead = true; }
        if matches!(block.kind, Kind::Quoted { .. }) {
            in_quote_lead = false;
            continue;
        }
        if in_quote_lead || block.signature || block.kind == Kind::Quote { continue; }
        blocks.push(block.clone());
    }
    crate::rte::html::to_text(&crate::rte::model::Doc { blocks })
}

fn closing_of(line: &str) -> Option<&'static str> {
    let t = line.trim().trim_end_matches([',', '.', '!', ' ']);
    CLOSINGS.iter().map(|c| c.0).find(|c| fold_eq(t, c))
}

fn greeting_of(line: &str) -> Option<&'static str> {
    let f = fold(line.trim());
    GREETINGS.iter().map(|g| g.word).find(|g| {
        let w = fold(g);
        f.strip_prefix(&w).is_some_and(|r| r.is_empty() || r.starts_with([' ', ',', '!']))
    })
}

/// What a message the user sent says about the style; `sender` is the user's name.
pub fn observe(text: &str, sender: &str) -> Obs {
    observe_style(text, sender, true)
}

fn observe_style(text: &str, sender: &str, completions: bool) -> Obs {
    let lines: Vec<&str> = own_part(text).into_iter().filter(|l| !l.trim().is_empty()).collect();
    let mut o = Obs { greet: lines.first().and_then(|l| greeting_of(l)), ..Obs::default() };
    let n = lines.len();
    // the closing is one of the last lines, after the first
    let mut end = n;
    for i in (1.max(n.saturating_sub(3))..n).rev() {
        if let Some(c) = closing_of(lines[i]) {
            o.close = Some(c);
            if let (Some(next), Some(me)) = (lines.get(i + 1), parse_name(sender)) {
                let next = next.trim();
                let full = [me.first.clone(), me.last.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ");
                if me.first.as_deref().is_some_and(|f| fold_eq(next, f)) { o.first_only = Some(true); }
                else if !full.is_empty() && fold_eq(next, &full) { o.first_only = Some(false); }
            }
            // A complete "Thanks!" can itself be the reply.
            if o.first_only.is_some() || !lines[i].trim_end().ends_with(['.', '!']) { end = i; }
            break;
        }
    }
    if completions {
        let start = usize::from(o.greet.is_some());
        // A clipped body can teach sentence starts, but cannot be treated as a whole reply.
        let body = lines[start..end].join("\n");
        let sample = learning_sample(&body);
        observe_completions(&sample.lines().collect::<Vec<_>>(), &mut o);
        if sample.len() != body.len() { o.reply = None; }
    }
    o
}

/// The sender's name as signed: the display name without a note in brackets ("Robin (work)").
pub fn sign_name(sender: &str, style: &Style) -> String {
    let Some(n) = parse_name(sender) else { return String::new() };
    let first = n.first.clone().unwrap_or_default();
    if style.first_only() && !first.is_empty() { return first; }
    [n.first, n.last].into_iter().flatten().collect::<Vec<_>>().join(" ")
}

/// Whether a signature holds the sender's name (full, or the first name as a word).
pub fn signature_has_name(signature: &str, sender: &str) -> bool {
    let Some(n) = parse_name(sender) else { return false };
    let sig = fold(signature);
    let words: Vec<&str> = sig.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let full = [n.first.clone(), n.last.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    (!full.is_empty() && sig.contains(&fold(&full))) || n.first.as_deref().is_some_and(|f| words.contains(&fold(f).as_str()))
}

/// What the suggestion is made from.
pub struct Input<'a> {
    pub text: &'a str,
    pub caret: usize,
    /// A reply's or forward's quote in the text: where it starts and ends (the same place while
    /// it is folded). Nothing is offered inside it; above it and below it are the user's own.
    pub quote: Option<(usize, usize)>,
    /// To: the people the greeting is for.
    pub to: &'a str,
    pub contacts: &'a [(String, String)],
    /// The user's own addresses (never greeted), lower or mixed case.
    pub own: &'a [String],
    /// The sending identity's display name and text signature.
    pub sender: &'a str,
    pub signature: &'a str,
    /// The text of the message being answered ("" for a new one).
    pub original: &'a str,
    /// The local hour (Good morning / afternoon / evening).
    pub hour: u32,
    /// [`context_key`] of `to`, `sender` and `text`, carried by the ghost.
    pub key: u64,
}

fn time_greeting(hour: u32) -> &'static str {
    match hour { 0..=11 => "Good morning", 12..=17 => "Good afternoon", _ => "Good evening" }
}

/// The candidates in rank order: the user's counts, then the default order.
fn ranked<'a, T>(items: &'a [T], key: impl Fn(&T) -> &'static str, counts: &BTreeMap<String, u32>, demote: impl Fn(&str) -> bool) -> Vec<&'a T> {
    let mut v: Vec<(usize, &T)> = items.iter().enumerate().collect();
    v.sort_by_key(|(i, t)| (demote(key(t)), std::cmp::Reverse(counts.get(key(t)).copied().unwrap_or(0)), *i));
    v.into_iter().map(|x| x.1).collect()
}

/// Where the caret could take a suggestion in the user's own block (above or below the quote).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub kind: Kind,
    /// Start and end of the user's own block the caret is in.
    pub block: (usize, usize),
    /// Where the caret's line starts.
    pub line: usize,
}

/// Whether `typed` can begin a greeting: a greeting part typed, or a greeting and a space.
fn could_greet(typed: &str) -> bool {
    GREETINGS.iter().any(|g| {
        prefix_chars(typed, g.word).is_some() || {
            let n = g.word.chars().count();
            let head: String = typed.chars().take(n).collect();
            fold_eq(&head, g.word) && typed.chars().nth(n) == Some(' ')
        }
    })
}

/// Whether `typed` can be (the start of) a closing.
fn could_close(typed: &str) -> bool {
    let core = typed.strip_suffix(',').unwrap_or(typed);
    CLOSINGS.iter().any(|c| prefix_chars(core, c.0).is_some())
}

/// The caret must be at the end of a line of the user's own text, after a typed prefix.
pub fn spot(text: &str, caret: usize, quote: Option<(usize, usize)>) -> Option<Spot> {
    if caret > text.len() || !text.is_char_boundary(caret) { return None; }
    if !(caret == text.len() || text[caret..].starts_with('\n')) { return None; }
    let block = match quote {
        Some((s, _)) if caret <= s => (0, s),
        Some((s, e)) if caret >= e.max(s) => (e.max(s), text.len()),
        Some(_) => return None,
        None => (0, text.len()),
    };
    let ls = text[..caret].rfind('\n').map_or(0, |p| p + 1).max(block.0);
    let typed = text[ls..caret].trim_start();
    if typed.trim().is_empty() || own_boundary(typed) { return None; }
    let before = &text[block.0..ls];
    if before.lines().any(own_boundary) { return None; }
    let kind = if before.trim().is_empty() && could_greet(typed) {
        Kind::Greeting
    } else if !before.trim().is_empty() && could_close(typed) {
        Kind::Closing
    } else {
        if typed.chars().count() < 3 { return None; }
        Kind::Phrase
    };
    Some(Spot { kind, block, line: ls })
}

/// The suggestion for the caret, if any.
pub fn suggest(i: &Input, style: &Style) -> Option<Ghost> {
    let sp = spot(i.text, i.caret, i.quote)?;
    let typed = i.text[sp.line..i.caret].trim_start();
    let before = &i.text[sp.block.0..sp.line];
    let mut previous_lines = before.lines().map(str::trim).filter(|line| !line.is_empty());
    let reply = sp.block.0 == 0 && previous_lines.next().is_none_or(|line| greeting_of(line).is_some())
        && previous_lines.next().is_none();
    let greeting = (sp.kind == Kind::Greeting).then(|| greeting(i, typed, style)).flatten();
    let closer = || closing(i, typed, style, sp.block.1).map(|insert| (Kind::Closing, insert));
    let (kind, insert) = if let Some(insert) = greeting {
        (Kind::Greeting, insert)
    } else if sp.kind == Kind::Closing && typed.ends_with(',') {
        closer()?
    } else {
        learned(i, style, typed, reply).or_else(|| (sp.kind == Kind::Closing).then(closer).flatten())?
    };
    let full = format!("{typed}{insert}");
    Some(Ghost { at: i.caret, len: i.text.len(), insert, full, kind, key: i.key })
}

fn learned(i: &Input, style: &Style, typed: &str, reply: bool) -> Option<(Kind, String)> {
    if style.phrases.is_empty() && style.replies.is_empty() { return None; }
    let sentence = typed.split_sentence_bounds().last()?.trim_start();
    if sentence.len() >= MAX_COMPLETION_BYTES || sentence.chars().filter(|c| c.is_alphanumeric()).count() < 3 {
        return None;
    }
    let normalize = |s: &str| fold(&s.replace('’', "'"));
    let mut prefix = normalize(&sentence.split_whitespace().collect::<Vec<_>>().join(" "));
    if sentence.ends_with(char::is_whitespace) { prefix.push(' '); }
    let original: HashSet<String> = own_part(learning_sample(i.original)).into_iter()
        .flat_map(|line| terms(line)).collect();
    let phrases = style.phrases.iter().map(|(s, c)| (s, *c, Kind::Phrase));
    let replies = style.replies.iter().filter(|_| reply && sentence == typed).map(|(s, c)| (s, *c, Kind::Reply));
    phrases.chain(replies).filter_map(|(text, count, kind)| {
        if count < MIN_USES || !normalize(text).starts_with(&prefix) { return None; }
        let suffix = rest_after(text, prefix.chars().count());
        if suffix.is_empty() { return None; }
        let shared: HashSet<_> = terms(suffix).filter(|word| original.contains(word)).collect();
        let score = u64::from(count) + 2 * shared.len() as u64;
        Some(((score, kind == Kind::Reply, suffix.len(), text), kind, suffix))
    }).max_by(|a, b| a.0.cmp(&b.0)).map(|(_, kind, suffix)| (kind, suffix.to_string()))
}

fn terms(text: &str) -> impl Iterator<Item = String> + '_ {
    text.unicode_words().filter(|word| word.chars().filter(|c| c.is_alphabetic()).count() >= 4).map(fold)
}

fn greeting(i: &Input, typed: &str, style: &Style) -> Option<String> {
    let who = who(i.to, i.contacts, i.own);
    let formal = formal_original(i.original);
    let now = time_greeting(i.hour);
    let order = ranked(GREETINGS, |g| g.word, &style.greet, |w| w.starts_with("Good ") && w != now);
    for (rank, g) in order.into_iter().enumerate() {
        let names = names_text(g, &who, formal && g.word == "Dear");
        // the greeting itself, part typed: "H", "Hel", "Good m"
        if let Some(n) = prefix_chars(typed, g.word) {
            let min = if rank == 0 { 1 } else { 2 };
            if n < min { continue; }
            let rest = rest_after(g.word, n);
            let out = match &names {
                Some(names) => format!("{rest} {names},"),
                None if !rest.is_empty() => rest.to_string(),
                None => continue,
            };
            return Some(out);
        }
        // the greeting and a space, then the names part typed: "Hi ", "Hi An"
        let Some(n) = prefix_chars(&typed.chars().take(g.word.chars().count()).collect::<String>(), g.word) else { continue };
        let after: String = typed.chars().skip(n).collect();
        let Some(tail) = after.strip_prefix(' ') else { continue };
        let Some(names) = names else { continue };
        let k = prefix_chars(tail, &names)?;
        let rest = rest_after(&names, k);
        if rest.is_empty() { return None; }
        return Some(format!("{rest},"));
    }
    None
}

/// The closing for `typed`; `end` is where the user's block ends (the quote, or the text's
/// end): the signature and the next line are looked for only up to there.
fn closing(i: &Input, typed: &str, style: &Style, end: usize) -> Option<String> {
    let (core, comma) = match typed.strip_suffix(',') { Some(c) => (c, true), None => (typed, false) };
    // the phrase first (every closing needs its own number of letters, whatever the ranking:
    // "Th", "Che", "Be" stay sentence starts), then the name line only for a match
    let order = ranked(CLOSINGS, |c| c.0, &style.close, |_| false);
    let rest = order.into_iter().find_map(|(phrase, min)| {
        if comma { return fold_eq(core, phrase).then_some(None); }
        let n = prefix_chars(core, phrase)?;
        (n == phrase.chars().count() || n >= *min).then(|| Some(rest_after(phrase, n)))
    })?;
    let name = sign_name(i.sender, style);
    let after = &i.text[i.caret..end.max(i.caret).min(i.text.len())];
    let next_line = after.strip_prefix('\n').and_then(|a| a.lines().next()).unwrap_or("");
    // the signature is looked for in the user's own text after the caret, on both sides of the
    // quote but never in it (a reply's signature sits under the quote by default)
    let sig_below = || {
        let first_sig = i.signature.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        let has = |t: &str| t.lines().any(|l| l.trim_end() == "--" || (!first_sig.is_empty() && fold_eq(l.trim(), first_sig)));
        let rest = &i.text[i.caret.min(i.text.len())..];
        match i.quote {
            Some((qs, qe)) if i.caret <= qs => has(&i.text[i.caret..qs]) || has(&i.text[qe.max(qs).min(i.text.len())..]),
            _ => has(rest),
        }
    };
    let name_part = if name.is_empty() || fold_eq(next_line.trim(), &name) || (!i.signature.trim().is_empty() && sig_below() && signature_has_name(i.signature, i.sender)) {
        String::new()
    } else {
        format!("\n{name}")
    };
    let out = match rest {
        None if name_part.is_empty() => return None,
        None => name_part,
        Some(r) => format!("{r},{name_part}"),
    };
    (out != ",").then_some(out)
}

// ---- the style table: kept counts, and what this session saw in its caches

static SAVED: Mutex<Option<(String, Style)>> = Mutex::new(None);
#[derive(Default)]
struct SessionLearning {
    style: Style,
    names: crate::rte::spell::NameCounts,
    seen: HashSet<String>,
}

static SESSION: Mutex<Option<SessionLearning>> = Mutex::new(None);

fn read_file(p: &std::path::Path) -> Style {
    let value = read_json(p);
    let mut style = Style::from_json(&value);
    Arc::make_mut(&mut style.phrases).retain(|_, count| *count >= MIN_USES);
    Arc::make_mut(&mut style.replies).retain(|_, count| *count >= MIN_USES);
    style
}

fn read_json(path: &std::path::Path) -> Value {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn saved(login: &str) -> Style {
    let Some(dir) = crate::login_data_dir(login) else { return Style::default(); };
    let mut g = SAVED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, style)) = g.as_ref().filter(|(owner, _)| owner == &login) { return style.clone(); }
    let style = read_file(&dir.join("compose-style.json"));
    *g = Some((login.into(), style.clone()));
    style
}

/// The style the suggestions rank by: the kept counts and what this session saw.
pub fn style(login: &str) -> Style {
    let s = saved(login);
    let g = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    g.as_ref().map_or(s.clone(), |session| s.merged(&session.style))
}

/// A reader sees either the old counts or the whole newly written file.
fn add_to_file(p: &std::path::Path, o: &Obs) -> std::io::Result<Style> {
    let mut sample = Style::default();
    sample.add(o);
    update_learning_file(p, &sample, Some(o))
}

fn update_learning_file(path: &std::path::Path, sample: &Style, sent: Option<&Obs>) -> std::io::Result<Style> {
    let before = read_json(path);
    let mut style = read_file(path);
    if let Some(obs) = sent { style.add_conventions(obs); }
    let pending_path = path.with_file_name(CANDIDATES_FILE);
    let before_pending = read_json(&pending_path);
    let mut pending: BTreeMap<String, u32> = serde_json::from_value(before_pending.clone()).unwrap_or_default();
    pending.retain(|k, v| k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()) && (1..MIN_USES).contains(v));
    for (kind, observed, saved, cap) in [
        ("phrases", &sample.phrases, &mut style.phrases, PHRASE_LIMIT),
        ("replies", &sample.replies, &mut style.replies, REPLY_LIMIT),
    ] {
        let saved = Arc::make_mut(saved);
        let mut promoted = BTreeSet::new();
        for (text, &uses) in observed.iter().filter(|(text, _)| completion_text(text)) {
            let id = completion_key(kind, text);
            let count = saved.get(text).or_else(|| pending.get(&id)).copied().unwrap_or(0);
            let next = if sent.is_some() { count.saturating_add(uses) } else { count.max(uses) };
            if next >= MIN_USES {
                if !saved.contains_key(text) { promoted.insert(text.clone()); }
                pending.remove(&id);
                saved.insert(text.clone(), next);
            } else {
                pending.insert(id, next);
            }
        }
        retain_promotions(saved, cap, observed, &promoted);
    }
    let next = style.to_json();
    let committed = next != before;
    if committed { crate::settings::write_text(path, &next.to_string())?; }
    retain_frequent(&mut pending, CANDIDATE_LIMIT, true);
    let pending = json!(pending);
    if pending != before_pending && (pending.as_object().is_some_and(|m| !m.is_empty()) || !before_pending.is_null()) {
        if let Err(error) = crate::settings::write_text(&pending_path, &pending.to_string()) {
            // The style write is authoritative. Retry only the candidate write without replaying the observation.
            retry_candidate_write(pending_path, before_pending, pending);
            if !committed { return Err(error); }
        }
    }
    Ok(style)
}

fn retry_candidate_write(path: std::path::PathBuf, before: Value, after: Value) {
    let Some(dir) = path.parent() else { return; };
    let Some(owner) = dir.file_name().and_then(|name| name.to_str()) else { return; };
    if crate::login_data_dir(owner).as_deref() != Some(dir) { return; }
    let owner = owner.to_string();
    enqueue_learning(move || with_learning_login(&owner, |_| {
        let _guard = crate::device_sync::lock_files();
        if read_json(&path) == before {
            let _ = crate::settings::write_text(&path, &after.to_string());
        }
    }));
}

/// What a message being sent says about the style (its own text, above and below the quote):
/// kept with the send and counted by [`learn`] once the message has really gone.
pub fn observe_sent(own_text: &str, sender: &str, signature: &str) -> Option<Obs> {
    Some(observe(&without_signature(own_text, signature), sender)).filter(|o| *o != Obs::default())
}

/// `text` without the sender's signature (its lines, the last place they follow one another,
/// with the "-- " line before them): with the separator off and the signature under the quote it
/// would otherwise follow the closing and hide it from [`observe`].
pub fn without_signature(text: &str, signature: &str) -> String {
    without_signature_lines(text, &[signature])
}

fn signature_span(lines: &[&str], signature: &str) -> Option<(usize, usize)> {
    let sig: Vec<&str> = signature.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if sig.is_empty() { return None; }
    for start in (0..lines.len()).rev() {
        if !fold_eq(lines[start].trim(), sig[0]) { continue; }
        let (mut k, mut j) = (1, start + 1);
        while k < sig.len() && j < lines.len() {
            if lines[j].trim().is_empty() { j += 1; continue; }
            if !fold_eq(lines[j].trim(), sig[k]) { break; }
            k += 1;
            j += 1;
        }
        if k < sig.len() { continue; }
        let from = if start > 0 && lines[start - 1].trim_end() == "--" { start - 1 } else { start };
        return Some((from, j));
    }
    None
}

fn without_signature_lines(text: &str, signatures: &[&str]) -> String {
    let mut lines: Vec<_> = text.lines().collect();
    if let Some((start, end)) = signatures.iter().filter_map(|sig| signature_span(&lines, sig))
        .max_by_key(|&(start, end)| (end - start, end)) {
        lines.drain(start..end);
        lines.join("\n")
    } else {
        text.to_string()
    }
}

/// Counts a message that went out (its send succeeded and can no longer be undone).
pub fn learn(login: &str, obs: Option<&Obs>, names: &crate::rte::spell::Names) {
    if obs.is_none() && names.is_empty() { return; }
    with_learning_login(login, |dir| {
        if let Some(obs) = obs {
            let _guard = crate::device_sync::lock_files();
            let path = dir.join("compose-style.json");
            let before = read_file(&path);
            if let Ok(style) = add_to_file(&path, obs) {
                if style != before {
                    *SAVED.lock().unwrap_or_else(|e| e.into_inner()) = Some((login.into(), style));
                    crate::device_sync::changed();
                }
            }
        }
        crate::rte::spell::learn_names(names, &Default::default());
    });
}

fn with_learning_login(login: &str, update: impl FnOnce(&std::path::Path)) {
    let Some(dir) = crate::login_data_dir(login) else { return; };
    // Sign-out removes the inventory row and wipes its files while holding this same lock.
    let _ = crate::oauth::with_inventory(|rows| {
        if rows.iter().any(|row| row.key == login) { update(&dir); }
    });
}

pub(crate) fn invalidate_saved_style() { *SAVED.lock().unwrap_or_else(|e| e.into_inner()) = None; }

/// One of the user's own messages found in a cache, to be read off the UI thread.
pub struct Found {
    body: Option<Arc<crate::Prepared>>,
    preview: String,
    /// The name of the identity it was sent from.
    sender: String,
    address: String,
    identity_id: Option<String>,
    /// The greeting was counted from its preview already.
    greet_seen: bool,
    style: bool,
    phrases: bool,
    names: bool,
}

/// The name of the identity (address, name) `from` is, or "".
pub fn sender_for(from: &str, ids: &[(String, String)]) -> String {
    ids.iter().find(|(e, _)| e.trim().eq_ignore_ascii_case(from.trim())).map(|x| x.1.clone()).unwrap_or_default()
}

fn from_of(m: &Value) -> String {
    m["from"].as_array().and_then(|a| a.first()).and_then(|f| f["email"].as_str()).unwrap_or("").to_string()
}

/// The user's own messages in memory (opened bodies, list previews) not read yet this session:
/// each message once (the seen check comes before anything is converted), each credited to the
/// identity it came from. `ids`: (address, name) of every identity; `login`: other own addresses.
pub(crate) fn owns_cache_scope(scope: &str, login: &str) -> bool {
    !login.is_empty() && scope.strip_prefix("account:").and_then(|s| s.split_once('\n'))
        .is_some_and(|(owner, _)| owner == login)
}

pub fn collect_cached(owner: &str, ids: &[(String, String)], login: &[String], sent: Option<(&str, &str)>, smart: bool, spelling: bool) -> Vec<Found> {
    let own: HashSet<String> = ids.iter().map(|x| x.0.to_lowercase()).chain(login.iter().map(|a| a.to_lowercase())).filter(|a| !a.is_empty()).collect();
    if own.is_empty() { return vec![]; }
    let mut g = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let seen = &mut g.get_or_insert_with(Default::default).seen;
    let mut out = vec![];
    crate::bodycache::with(|b| b.each(|account, id, m, prepared| {
        if !owns_cache_scope(account, owner) { return; }
        if m["keywords"]["$draft"] == true { return; }
        let sent = sent.is_some_and(|(scope, mailbox)| scope == account && m["mailboxIds"][mailbox] == true);
        let Some(p) = prepared else { return };
        let from = from_of(m);
        if !own.contains(&from.to_lowercase()) { return; }
        let key = format!("b:{account}:{id}");
        let style = smart && seen.insert(key);
        let phrases = smart && sent && seen.insert(format!("s:{account}:{id}"));
        let names = spelling && sent && seen.insert(format!("n:{account}:{id}"));
        if !style && !phrases && !names { return; }
        let greet_seen = seen.contains(&format!("p:{account}:{id}"));
        out.push(Found { body: Some(p.clone()), preview: String::new(), sender: sender_for(&from, ids), address: from,
            identity_id: m["identityId"].as_str().map(str::to_string), greet_seen, style, phrases, names });
    }));
    if !smart { return out; }
    crate::listcache::with(|c| c.each_login_row(owner, |account, m| {
        if m["keywords"]["$draft"] == true { return; }
        let Some(id) = m["id"].as_str().map(crate::unified::real_id) else { return };
        let key = format!("p:{account}:{id}");
        if seen.contains(&key) || seen.contains(&format!("b:{account}:{id}")) { return; }
        seen.insert(key);
        let from = from_of(m);
        if !own.contains(&from.to_lowercase()) { return; }
        let preview = m["preview"].as_str().unwrap_or("").to_string();
        if !preview.is_empty() {
            out.push(Found { body: None, preview, sender: String::new(), address: from, identity_id: None, greet_seen: false, style: true, phrases: false, names: false });
        }
    }));
    out
}

/// Reads what [`collect_cached`] found into the session's table (converting HTML bodies to
/// text, so it runs on a worker).
pub(crate) struct IdentitySignature {
    pub id: String,
    pub address: String,
    pub text: String,
    pub html: String,
}

pub(crate) fn without_identity_signature(text: &str, identity: Option<&str>, address: &str, signatures: &[IdentitySignature]) -> String {
    let candidates = signatures.iter().filter(|sig| {
        identity.filter(|id| !id.is_empty()).map_or_else(|| sig.address.eq_ignore_ascii_case(address), |id| sig.id == id)
    });
    let variants: Vec<_> = candidates.flat_map(|sig| [sig.text.clone(), crate::rte::html::html_text(&sig.html)]).collect();
    without_signature_lines(text, &variants.iter().map(String::as_str).collect::<Vec<_>>())
}

fn cached_observation(f: &Found, signatures: &[IdentitySignature]) -> (Obs, crate::rte::spell::Names) {
        match &f.body {
            Some(p) => {
                let text = if let Some(html) = p.html.as_deref().filter(|_| p.text.trim().is_empty() || f.phrases || f.names) {
                    written_doc(&crate::rte::model::Doc { blocks: crate::rte::html::import_for_learning(html) })
                } else {
                    p.text.to_string()
                };
                let text = without_identity_signature(&text, f.identity_id.as_deref(), &f.address, signatures);
                let mut o = if f.style || f.phrases { observe_style(&text, &f.sender, f.phrases) } else { Obs::default() };
                if f.greet_seen || !f.style { o.greet = None; }
                if !f.style { o.close = None; o.first_only = None; }
                let names = if f.names { crate::rte::spell::observe_names(&text) } else { Default::default() };
                (o, names)
            }
            None => (Obs { greet: greeting_of(&f.preview), ..Obs::default() }, Default::default()),
        }
}

fn learn_cached(owner: &str, found: Vec<Found>, gen: u64, signatures: Vec<IdentitySignature>, smart: bool, spelling: bool) {
    let observations: Vec<_> = found.iter().map(|f| cached_observation(f, &signatures)).collect();
    let (style, names) = {
        let mut g = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let now = SESSION_GEN.load(std::sync::atomic::Ordering::SeqCst);
        let Some(session) = merge_session(&mut g, observations, gen, now) else { return; };
        (session.style.clone(), session.names.clone())
    };
    with_learning_login(owner, |dir| {
        if smart { save_cached_completions(owner, dir, &style); }
        if spelling { crate::rte::spell::learn_names(&Default::default(), &names); }
    });
}

fn merge_session(slot: &mut Option<SessionLearning>, observations: Vec<(Obs, crate::rte::spell::Names)>, gen: u64, now: u64) -> Option<&SessionLearning> {
    if gen != now { return None; }
    let session = slot.get_or_insert_with(Default::default);
    session.style.add_batch(observations.iter().map(|(obs, _)| obs));
    crate::rte::spell::count_name_batch(&mut session.names, observations.iter().map(|(_, names)| names));
    Some(session)
}

/// Cached bodies can include messages already counted at send time or in an earlier session.
/// Use their frequency as a lower bound so reopening the same messages cannot raise it again.
fn save_cached_completions(owner: &str, dir: &std::path::Path, observed: &Style) {
    if observed.phrases.is_empty() && observed.replies.is_empty() { return; }
    let _guard = crate::device_sync::lock_files();
    let path = dir.join("compose-style.json");
    let before = read_file(&path);
    match update_learning_file(&path, observed, None) {
        Ok(next) if next != before => {
            *SAVED.lock().unwrap_or_else(|e| e.into_inner()) = Some((owner.to_string(), next));
            crate::device_sync::changed();
        }
        _ => {}
    }
}

/// Reads the user's own messages in memory into the session's table, off the UI thread when
/// there is anything new: nothing is fetched for it.
pub fn scan_caches(owner: &str, ids: Vec<(String, String)>, login: Vec<String>, signatures: Vec<IdentitySignature>, sent: Option<(&str, &str)>, smart: bool, spelling: bool) {
    let gen = SESSION_GEN.load(std::sync::atomic::Ordering::SeqCst);
    let found = collect_cached(owner, &ids, &login, sent, smart, spelling);
    if found.is_empty() { return; }
    let owner = owner.to_string();
    enqueue_learning(move || learn_cached(&owner, found, gen, signatures, smart, spelling));
}

static LEARNING_JOBS: (Mutex<usize>, std::sync::Condvar) = (Mutex::new(0), std::sync::Condvar::new());

struct LearningJob;
impl Drop for LearningJob {
    fn drop(&mut self) {
        *LEARNING_JOBS.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        LEARNING_JOBS.1.notify_all();
    }
}

pub(crate) fn enqueue_learning(job: impl FnOnce() + Send + 'static) {
    *LEARNING_JOBS.0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    let ticket = LearningJob;
    std::thread::spawn(move || { let _ticket = ticket; job(); });
}

pub(crate) fn drain_learning(timeout: std::time::Duration) {
    let jobs = LEARNING_JOBS.0.lock().unwrap_or_else(|e| e.into_inner());
    drop(LEARNING_JOBS.1.wait_timeout_while(jobs, timeout, |jobs| *jobs > 0).unwrap_or_else(|e| e.into_inner()));
}

/// Bumped when a session ends: a scan begun before it merges nothing.
static SESSION_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Forgets cached style on any account change and invalidates scans still running.
pub fn forget_session() {
    let mut g = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    SESSION_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    *g = None;
    *SAVED.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input<'a>(text: &'a str, to: &'a str) -> Input<'a> {
        Input { text, caret: text.len(), quote: None, to, contacts: &[], own: &[], sender: "Robin Ashgrove", signature: "", original: "", hour: 9, key: 0 }
    }

    fn sug(i: &Input) -> Option<String> { suggest(i, &Style::default()).map(|g| g.insert) }

    #[test]
    fn rereview_42_01_cached_html_drops_nested_quote_content_and_outlook_headers() {
        let html = "<p>The meeting works.</p><blockquote><h2>Quoted heading</h2><blockquote type='cite'><ul><li>Nested quote</li></ul></blockquote><table><tr><td>Quoted table</td></tr></table></blockquote><div>From: Person</div><div>Sent: Thursday</div><p>Quoted Outlook body</p>";
        let msg = Found { body: Some(Arc::new(crate::Prepared { html: Some(html.into()), text: "".into(), remote: false, sanitized: "".into() })), preview: String::new(), sender: String::new(), address: String::new(), identity_id: None, greet_seen: false, style: true, phrases: true, names: true };
        let (obs, _) = cached_observation(&msg, &Vec::new());
        assert_eq!(obs.reply.as_deref(), Some("The meeting works."));
        assert!(obs.phrases.iter().all(|text| !text.contains("Quoted")));
    }

    #[test]
    fn rereview_42_02_complete_html_signature_wins_over_its_plain_suffix() {
        let pair = [IdentitySignature { id: "other".into(), address: "me@example.test".into(), text: "The meeting works.".into(), html: String::new() },
            IdentitySignature { id: "selected".into(), address: "me@example.test".into(), text: "Robin Ashgrove".into(), html: "<p>Northwind Studio</p><p>Robin Ashgrove</p>".into() }];
        let text = "The meeting works.\n\nNorthwind Studio\nRobin Ashgrove";
        assert_eq!(without_identity_signature(text, Some("selected"), "me@example.test", &pair).trim(), "The meeting works.");
    }

    #[test]
    fn rereview_42_04_quit_waits_until_queued_learning_is_finished() {
        let (release, wait) = std::sync::mpsc::channel();
        let (finished, result) = std::sync::mpsc::channel();
        enqueue_learning(move || {
            wait.recv().unwrap();
            finished.send(()).unwrap();
        });
        let (drained, done) = std::sync::mpsc::channel();
        let drain = std::thread::spawn(move || { drain_learning(std::time::Duration::from_secs(2)); drained.send(()).unwrap(); });
        let early = done.recv_timeout(std::time::Duration::from_millis(100));
        release.send(()).unwrap();
        drain.join().unwrap();
        result.recv().unwrap();
        assert_eq!(early, Err(std::sync::mpsc::RecvTimeoutError::Timeout));
    }

    #[test]
    fn third_review_42_01_quit_drain_returns_by_its_deadline() {
        use std::{sync::mpsc, time::Duration};
        let (release, wait) = mpsc::channel();
        enqueue_learning(move || { let _ = wait.recv(); });
        let (drained, done) = mpsc::channel();
        let drain = std::thread::spawn(move || {
            drain_learning(Duration::from_millis(30));
            drained.send(()).unwrap();
        });
        let result = done.recv_timeout(Duration::from_secs(1));
        release.send(()).unwrap();
        drain.join().unwrap();
        assert_eq!(result, Ok(()));
    }

    #[test]
    fn third_review_42_02_promotion_uses_the_saved_count_for_the_entire_batch() {
        let dir = std::env::temp_dir().join(crate::login_store::new_id());
        let path = dir.join("compose-style.json");
        let full: BTreeMap<_, _> = (0..REPLY_LIMIT).map(|n| {
            let first = char::from(b'a' + (n / 26) as u8);
            let second = char::from(b'a' + (n % 26) as u8);
            (format!("A regular reply code{first}{second}."), 12)
        }).collect();
        let last = full.keys().next_back().unwrap().clone();
        crate::settings::write_text(&path, &json!({"replies": full}).to_string()).unwrap();
        let new = "A fresh reply.";
        let sample = Style { replies: Arc::new(BTreeMap::from([(new.into(), 3), (last.clone(), 3)])), ..Default::default() };
        let saved = update_learning_file(&path, &sample, None).unwrap();
        assert_eq!(saved.replies.get(new), Some(&3));
        assert_eq!(saved.replies.get(&last), Some(&12));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rereview_42_05_new_promotion_survives_a_full_table() {
        let dir = std::env::temp_dir().join(crate::login_store::new_id());
        let path = dir.join("compose-style.json");
        let full: BTreeMap<_, _> = (0..REPLY_LIMIT).map(|n| {
            let first = char::from(b'a' + (n / 26) as u8);
            let second = char::from(b'a' + (n % 26) as u8);
            (format!("A regular reply code{first}{second}."), 12)
        }).collect();
        crate::settings::write_text(&path, &json!({"replies": full}).to_string()).unwrap();
        let reply = "The meeting works.";
        let obs = observe(reply, "");
        for _ in 0..3 { add_to_file(&path, &obs).unwrap(); }
        assert_eq!(read_file(&path).replies.get(reply), Some(&3));
        add_to_file(&path, &obs).unwrap();
        assert_eq!(read_file(&path).replies.get(reply), Some(&4));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rereview_42_06_a_failed_candidate_write_keeps_the_successful_style_result() {
        let dir = std::env::temp_dir().join(crate::login_store::new_id());
        let path = dir.join("compose-style.json");
        let candidates = path.with_file_name(CANDIDATES_FILE);
        std::fs::create_dir_all(&candidates).unwrap();
        let reply = "The meeting works.";
        crate::settings::write_text(&path, &json!({"replies": {(reply): 3}}).to_string()).unwrap();
        let saved = add_to_file(&path, &observe(reply, ""));
        assert_eq!(read_file(&path).replies[reply], 4);
        assert_eq!(saved.unwrap().replies[reply], 4);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn review_42_01_candidates_are_private_until_promoted_and_sensitive_text_is_rejected() {
        let dir = std::env::temp_dir().join(crate::login_store::new_id());
        let path = dir.join("compose-style.json");
        let phrase = "The meeting works for me.";
        let obs = observe(phrase, "");
        add_to_file(&path, &obs).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("The meeting"));
        let pending = read_json(&path.with_file_name(CANDIDATES_FILE));
        assert_eq!(pending[completion_key("replies", phrase)], 1);
        assert!(!pending.to_string().contains("The meeting"));
        for _ in 0..2 { add_to_file(&path, &obs).unwrap(); }
        assert_eq!(read_file(&path).replies[phrase], 3);
        for text in ["Let's meet at Oak Street.", "The mobile is +44 123 456.", "My room is Ⅲ."] {
            let obs = observe(text, "");
            assert!(obs.phrases.is_empty() && obs.reply.is_none(), "{text}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn review_42_02_unmarked_original_and_localized_forward_headers_stop_learning() {
        for header in ["Original message", "---------- İletilen mesaj ----------", "Message transféré :", "Weitergeleitete Nachricht:"] {
            let text = format!("The notes are ready.\n\n{header}\nThe quoted text is private.");
            let obs = observe(&text, "");
            assert_eq!(obs.reply.as_deref(), Some("The notes are ready."), "{header}");
        }
    }

    #[test]
    fn review_42_04_a_removed_login_cannot_be_recreated_by_pending_send_learning() {
        let login = crate::login_store::new_id();
        let dir = crate::login_data_dir(&login).unwrap();
        assert!(!dir.exists());
        learn(&login, Some(&observe("The notes are ready.", "")), &Default::default());
        assert!(!dir.exists(), "pending learning recreated a missing login directory");
    }

    #[test]
    fn a_sentence_start_needs_repetition_across_messages() {
        let mut style = Style::default();
        style.add(&observe("I'm available tomorrow morning. I'm available tomorrow morning.", "Robin"));
        style.add(&observe("I'm available tomorrow afternoon.", "Robin"));
        let i = input("I’m ava", "");
        assert!(suggest(&i, &style).is_none());
        style.add(&observe("I'm available tomorrow evening.", "Robin"));
        let ghost = suggest(&i, &style).unwrap();
        assert_eq!((ghost.kind, ghost.insert.as_str()), (Kind::Phrase, "ilable tomorrow"));
        let later_sentence = input("Thanks for checking. I’m ava", "");
        assert_eq!(suggest(&later_sentence, &style).unwrap().insert, "ilable tomorrow");
    }

    #[test]
    fn context_can_change_which_whole_reply_is_suggested() {
        let mut style = Style::default();
        let meeting = observe("Hi Anna,\n\nYes, the meeting works. See you there!\n\nBest,\nRobin", "Robin");
        let delivery = observe("Yes, the delivery works. Please confirm!", "Robin");
        for _ in 0..3 { style.add(&meeting); style.add(&delivery); }
        style.add(&meeting);
        let style = Style::from_json(&style.to_json());
        let mut i = input("Yes, the ", "");
        assert_eq!(suggest(&i, &style).unwrap().insert, "meeting works. See you there!");
        i.original = "Does the delivery work for you?";
        let ghost = suggest(&i, &style).unwrap();
        assert_eq!((ghost.kind, ghost.insert.as_str()), (Kind::Reply, "delivery works. Please confirm!"));
        i.quote = Some((0, i.caret + 1));
        assert!(suggest(&i, &style).is_none());
    }

    #[test]
    fn quotes_and_signatures_teach_no_completions() {
        let sent = "I'll send the notes.\n\nOn Monday, Niamh wrote:\n> Please keep this quoted line.\n\n-- \nPrivate signature";
        let obs = observe(sent, "Robin");
        assert_eq!(obs.reply.as_deref(), Some("I'll send the notes."));
        assert!(obs.phrases.iter().all(|phrase| phrase.starts_with("I'll send")));
        let forward = observe("A brief update.\n---------- Forwarded message ----------\nFrom: Niamh\nThe original text", "");
        assert_eq!(forward.reply.as_deref(), Some("A brief update."));
        let sig = "Private signature";
        let live = observe_sent("I'll send the notes.\n\nPrivate signature", "Robin", sig).unwrap();
        assert_eq!(live, obs);
    }

    #[test]
    fn saved_counts_accept_legacy_files_and_bound_large_tables() {
        let legacy = Style::from_json(&json!({"greet":{"Hi": 4}, "close":{"Best":2}, "signFirst":3}));
        assert_eq!(legacy.greet["Hi"], 4);
        assert_eq!(legacy.close["Best"], 2);
        assert!(legacy.first_only() && legacy.phrases.is_empty() && legacy.replies.is_empty());
        let mut counts = BTreeMap::new();
        for n in 0..PHRASE_LIMIT + 10 {
            let first = char::from(b'a' + (n / 26) as u8);
            let second = char::from(b'a' + (n % 26) as u8);
            counts.insert(format!("A common phrase {first}{second}"), n + 1);
        }
        counts.insert("A repeated oversized phrase ".repeat(20), 9000);
        let bounded = Style::from_json(&json!({"phrases": counts, "replies": counts}));
        assert_eq!((bounded.phrases.len(), bounded.replies.len()), (PHRASE_LIMIT, REPLY_LIMIT));
        assert!(!bounded.phrases.contains_key("A common phrase aa"));
        assert!(bounded.phrases.keys().all(|key| key.len() <= MAX_COMPLETION_BYTES));
        assert!(bounded.to_json().to_string().len() < 230 * 1024);
    }

    #[test]
    fn reopened_cache_counts_raise_a_floor_once() {
        let obs = observe("I'll send the notes.", "Robin");
        let dir = std::env::temp_dir().join(crate::login_store::new_id());
        let path = dir.join("compose-style.json");
        add_to_file(&path, &obs).unwrap();
        let mut cached = Style::default();
        for _ in 0..3 { cached.add(&obs); }
        update_learning_file(&path, &cached, None).unwrap();
        let saved = update_learning_file(&path, &cached, None).unwrap();
        assert_eq!(saved.replies["I'll send the notes."], 3);
        add_to_file(&path, &obs).unwrap();
        let saved = update_learning_file(&path, &cached, None).unwrap();
        assert_eq!(saved.replies["I'll send the notes."], 4);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_sent_bodies_teach_phrases_and_names_even_when_settings_are_enabled_separately() {
        let login = "sent-learning-scope";
        let scope = crate::login_store::account_scope(login, "primary");
        crate::bodycache::with(|b| {
            for (id, sent, draft) in [("sent", true, false), ("inbox", false, false), ("draft", true, true)] {
                b.put(&scope, id, json!({"id": id, "from":[{"email":"robin@example.test"}],
                    "mailboxIds": {"sent-box": sent}, "keywords":{"$draft": draft}}));
                b.put_prepared(&scope, id, Arc::new(crate::Prepared { html: None, text: id.into(), remote: false, sanitized: "".into() }));
            }
        });
        let ids = [("robin@example.test".into(), "Robin".into())];
        let sent = Some((scope.as_str(), "sent-box"));
        let spelling = collect_cached(login, &ids, &[], sent, false, true);
        assert_eq!(spelling.len(), 1);
        assert!(spelling[0].names && !spelling[0].phrases && spelling[0].body.as_ref().unwrap().text.as_ref() == "sent");
        let smart = collect_cached(login, &ids, &[], sent, true, false);
        assert!(smart.iter().any(|f| f.phrases && f.body.as_ref().unwrap().text.as_ref() == "sent"));
        assert!(smart.iter().all(|f| !f.names && f.body.as_ref().unwrap().text.as_ref() != "draft"));
        assert!(collect_cached(login, &ids, &[], sent, true, true).is_empty());
        crate::bodycache::with(|b| { for id in ["sent", "inbox", "draft"] { b.remove(&scope, id); } });
    }

    #[test]
    fn names_from_display_names() {
        let f = |s: &str| parse_name(s).and_then(|n| n.first);
        assert_eq!(f("Anna Smith").as_deref(), Some("Anna"));
        assert_eq!(f("Smith, Anna").as_deref(), Some("Anna"));
        assert_eq!(f("\"Smith, Anna\"").as_deref(), Some("Anna"));
        assert_eq!(f("Dr. Anna Smith").as_deref(), Some("Anna"));
        assert_eq!(f("Mr John Doe").as_deref(), Some("John"));
        assert_eq!(f("ANNA SMITH").as_deref(), Some("Anna"));
        assert_eq!(f("SMITH, ANNE-MARIE").as_deref(), Some("Anne-Marie"));
        assert_eq!(f("İREM YILDIZ").as_deref(), Some("İrem"));
        assert_eq!(f("IRMAK ŞAHİN").as_deref(), Some("Irmak"));
        assert_eq!(f("Anna Smith (ACME)").as_deref(), Some("Anna"));
        assert_eq!(f("Anna Smith | ACME Corp").as_deref(), Some("Anna"));
        assert_eq!(f("Anna Smith, PhD").as_deref(), Some("Anna"));
        assert_eq!(f("Robin (work)").as_deref(), Some("Robin"));
        assert_eq!(f("McKay"), Some("McKay".into()));
        assert_eq!(f("J. Smith"), None);
        assert_eq!(f("anna@example.com"), None);
        assert_eq!(f("Support desk"), None);
        assert_eq!(f("The Example Digest"), None);
        assert_eq!(f(""), None);
        let n = parse_name("Prof. Dr. Hana Ito").unwrap();
        assert_eq!((n.title.as_deref(), n.first.as_deref(), n.last.as_deref()), (Some("Prof. Dr."), Some("Hana"), Some("Ito")));
    }

    #[test]
    fn names_from_addresses() {
        assert_eq!(first_from_address("anna@example.com").as_deref(), Some("Anna"));
        assert_eq!(first_from_address("anna.smith@example.com").as_deref(), Some("Anna"));
        assert_eq!(first_from_address("ANNA_SMITH+news@example.com").as_deref(), Some("Anna"));
        assert_eq!(first_from_address("asmith@example.com"), None);
        assert_eq!(first_from_address("jdoe@example.com"), None);
        assert_eq!(first_from_address("j.smith@example.com"), None);
        assert_eq!(first_from_address("info@example.com"), None);
        assert_eq!(first_from_address("support.team@example.com"), None);
        assert_eq!(first_from_address("x9@example.com"), None);
    }

    #[test]
    fn groups_and_lists() {
        assert!(is_list_address("team@example.com"));
        assert!(is_list_address("dev-list@example.com"));
        assert!(is_list_address("all-staff@example.com"));
        assert!(is_list_address("rust-l@lists.example.org"));
        assert!(!is_list_address("anna@example.com"));
        assert!(!is_list_address("info@example.com"));
        assert_eq!(who("Project team: Ada <ada@example.com>, Ben <ben@example.com>;", &[], &[]), Who::All);
        assert_eq!(who("a@example.com, b@example.com, c@example.com", &[], &[]), Who::All);
        assert_eq!(who("team@example.com", &[], &[]), Who::All);
        assert_eq!(who("", &[], &[]), Who::Nobody);
        assert_eq!(who("asmith@example.com", &[], &[]), Who::Nobody);
        assert_eq!(who("info@example.com", &[], &[]), Who::Nobody);
    }

    #[test]
    fn the_address_book_name_wins() {
        let book = vec![("Anna Smith".to_string(), "as@example.com".to_string())];
        let w = who("\"SMITH A\" <as@example.com>", &book, &[]);
        assert_eq!(w, Who::People(vec![Name { title: None, first: Some("Anna".into()), last: Some("Smith".into()) }]));
    }

    #[test]
    fn greeting_for_one_two_and_many() {
        assert_eq!(sug(&input("Hi", "Anna Smith <anna@example.com>")).as_deref(), Some(" Anna,"));
        assert_eq!(sug(&input("Hi ", "Anna Smith <anna@example.com>")).as_deref(), Some("Anna,"));
        assert_eq!(sug(&input("hi ", "Anna Smith <anna@example.com>")).as_deref(), Some("Anna,"));
        assert_eq!(sug(&input("Hi An", "Anna Smith <anna@example.com>")).as_deref(), Some("na,"));
        assert_eq!(sug(&input("Hi Anna", "Anna Smith <anna@example.com>")), None);
        assert_eq!(sug(&input("Hi Bo", "Anna Smith <anna@example.com>")), None);
        assert_eq!(sug(&input("Hel", "Anna Smith <anna@example.com>")).as_deref(), Some("lo Anna,"));
        assert_eq!(sug(&input("Hi ", "Anna <anna@example.com>, Ben Ito <ben@example.com>")).as_deref(), Some("Anna and Ben,"));
        assert_eq!(sug(&input("Hi ", "a@example.com, b@example.com, c@example.com")).as_deref(), Some("all,"));
        assert_eq!(sug(&input("Hi ", "team@example.com")).as_deref(), Some("all,"));
        assert_eq!(sug(&input("Dear ", "Anna Smith <anna@example.com>")).as_deref(), Some("Anna,"));
        assert_eq!(sug(&input("Merhaba ", "Ayşe Yılmaz <ayse@example.com>, Can <can@example.com>")).as_deref(), Some("Ayşe ve Can,"));
        assert_eq!(sug(&input("Selam ", "team@example.com")).as_deref(), Some("herkese,"));
        assert_eq!(sug(&input("SAYIN ", "Ayşe Yılmaz <ayse@example.com>")).as_deref(), Some("Ayşe Yılmaz,"));
        assert_eq!(sug(&input("Sayin ", "info@example.com, x@example.com, y@example.com")).as_deref(), Some("Yetkili,"));
        // email-only recipients: a clear first name, else nothing after "Hi "
        assert_eq!(sug(&input("Hi ", "anna.smith@example.com")).as_deref(), Some("Anna,"));
        assert_eq!(sug(&input("Hi ", "asmith@example.com")), None);
        // no recipient: only the greeting word is completed
        assert_eq!(sug(&input("Goo", "")).as_deref(), Some("d morning"));
        assert_eq!(sug(&input("Hi", "")), None);
    }

    #[test]
    fn greeting_only_on_the_first_line_and_good_follows_the_clock() {
        let to = "Anna <anna@example.com>";
        assert_eq!(sug(&input("\n\nHi ", to)).as_deref(), Some("Anna,"));
        assert_eq!(sug(&input("Thanks for this.\n\nHi ", to)), None);
        let mut i = input("Good ", to);
        assert_eq!(sug(&i).as_deref(), Some("morning Anna,"));
        i.hour = 15;
        assert_eq!(sug(&i).as_deref(), Some("afternoon Anna,"));
        i.hour = 20;
        assert_eq!(sug(&i).as_deref(), Some("evening Anna,"));
        // the top greeting takes one letter, others two
        assert_eq!(sug(&input("H", to)).as_deref(), Some("i Anna,"));
        assert_eq!(sug(&input("D", to)), None);
        assert_eq!(sug(&input("De", to)).as_deref(), Some("ar Anna,"));
    }

    #[test]
    fn dear_mirrors_a_formal_original() {
        let to = "Dr. Hana Ito <hana@example.com>";
        let mut i = input("Dear ", to);
        assert_eq!(sug(&i).as_deref(), Some("Hana,"));
        i.original = "Dear Dr. Ashgrove,\n\nplease find attached";
        assert_eq!(sug(&i).as_deref(), Some("Dr. Ito,"));
        let mut j = input("Dear ", "Anna Smith <anna@example.com>");
        j.original = "Dear Mr Ashgrove,\nthanks";
        assert_eq!(sug(&j).as_deref(), Some("Anna Smith,"));
        j.original = "Hi Robin,\nthanks";
        assert_eq!(sug(&j).as_deref(), Some("Anna,"));
        assert!(formal_original("Sayın Ahmet Bey,\n..."));
        assert!(formal_original("> Dear Robin Ashgrove,"));
        assert!(!formal_original("Dear Robin,"));
        assert!(!formal_original("Hello,\nDear Mr X"));
    }

    #[test]
    fn closings_complete_with_the_name() {
        let mut i = input("Hi Anna,\n\nThe plan works.\n\nKi", "");
        assert_eq!(sug(&i).as_deref(), Some("nd regards,\nRobin Ashgrove"));
        i.text = "Hi Anna,\n\nThe plan works.\n\nkind regards,";
        i.caret = i.text.len();
        assert_eq!(sug(&i).as_deref(), Some("\nRobin Ashgrove"));
        i.text = "Hi Anna,\n\nThe plan works.\n\nSay";
        i.caret = i.text.len();
        assert_eq!(sug(&i).as_deref(), Some("gılarımla,\nRobin Ashgrove"));
        i.text = "Hi Anna,\n\nThe plan works.\n\nTeş";
        i.caret = i.text.len();
        assert_eq!(sug(&i).as_deref(), Some("ekkürler,\nRobin Ashgrove"));
        // sentence starts are not closings
        for t in ["Hi Anna,\n\nTh", "Hi Anna,\n\nThe", "Hi Anna,\n\nChe", "Hi Anna,\n\nBe", "Hi Anna,\n\nK"] {
            i.text = t;
            i.caret = t.len();
            assert_eq!(sug(&i), None, "{t}");
        }
        // no closing on the first line or below the signature
        i.text = "Ki";
        i.caret = 2;
        assert_ne!(suggest(&i, &Style::default()).map(|g| g.kind), Some(Kind::Closing));
        i.text = "Hi\n\n-- \nRobin\nKi";
        i.caret = i.text.len();
        assert_eq!(sug(&i), None);
    }

    #[test]
    fn a_signature_with_the_name_drops_the_name_line() {
        assert!(signature_has_name("Robin Ashgrove\nExample Studio", "Robin Ashgrove"));
        assert!(signature_has_name("— Robin | Example Studio", "Robin Ashgrove"));
        assert!(!signature_has_name("Example Studio\n+1 555 0100", "Robin Ashgrove"));
        assert!(!signature_has_name("Robinson & Co", "Robin Ashgrove"));
        let text = "Hi Anna,\n\nThe plan works.\n\nKi\n\n-- \nRobin Ashgrove\nExample Studio";
        let mut i = input(text, "");
        i.caret = text.find("Ki").unwrap() + 2;
        i.signature = "Robin Ashgrove\nExample Studio";
        assert_eq!(sug(&i).as_deref(), Some("nd regards,"));
        // the identity's signature is not in this message (turned off): the name is added
        let text2 = "Hi Anna,\n\nThe plan works.\n\nKi";
        let mut j = input(text2, "");
        j.signature = "Robin Ashgrove\nExample Studio";
        assert_eq!(sug(&j).as_deref(), Some("nd regards,\nRobin Ashgrove"));
        // a signature without the name keeps the name line
        i.signature = "Example Studio";
        let text3 = "Hi Anna,\n\nThe plan works.\n\nKi\n\n-- \nExample Studio";
        i.text = text3;
        i.caret = text3.find("Ki").unwrap() + 2;
        assert_eq!(sug(&i).as_deref(), Some("nd regards,\nRobin Ashgrove"));
    }

    #[test]
    fn only_at_the_end_of_a_line_and_never_in_the_quote() {
        let text = "Hi \nmore";
        let mut i = input(text, "Anna <anna@example.com>");
        i.caret = 2;
        assert_eq!(sug(&i), None, "caret inside the line");
        i.caret = 3;
        assert_eq!(sug(&i).as_deref(), Some("Anna,"));
        let q = "Thanks!\n\nOn Mon, Anna wrote:\n> Best\n> Ki";
        let mut j = input(q, "");
        j.quote = Some((q.find("On Mon").unwrap(), q.len()));
        assert_eq!(sug(&j), None);
        j.quote = None;
        assert_eq!(sug(&j), None, "a quoted line");
    }

    #[test]
    fn returning_to_a_login_reads_style_again_after_the_switch() {
        let owner = crate::login_store::new_id();
        let login = crate::login_data_dir(&owner).unwrap();
        let path = login.join("compose-style.json");
        let first = saved(&owner).to_json();
        let new = observe("Hello Dana,\n\nA quick update.\n\nRegards,\nSam", "Sam");
        let persisted = add_to_file(&path, &new).unwrap().to_json();
        assert_ne!(first, persisted);
        assert_eq!(saved(&owner).to_json(), first);
        forget_session();
        assert_eq!(saved(&owner).to_json(), persisted);
    }

    #[test]
    fn style_ranks_and_learns() {
        let mut s = Style::default();
        // default: Kind regards first; "Best" ranks "Best regards" over "Best"
        let mut i = input("Hello\n\nok\n\nBest", "");
        assert_eq!(suggest(&i, &s).unwrap().insert, " regards,\nRobin Ashgrove");
        for _ in 0..3 { s.add(&observe("Hi Anna,\n\nok\n\nBest,\nRobin\n\nOn Mon, Anna wrote:\n> Kind regards", "Robin Ashgrove")); }
        assert_eq!(s.close.get("Best"), Some(&3));
        assert_eq!(s.greet.get("Hi"), Some(&3));
        assert!(s.first_only());
        assert_eq!(suggest(&i, &s).unwrap().insert, ",\nRobin");
        // "He": Hello over Hey by default, Hey once learned
        i.text = "He";
        i.caret = 2;
        i.to = "Anna <anna@example.com>";
        assert_eq!(suggest(&i, &Style::default()).unwrap().insert, "llo Anna,");
        let mut t = Style::default();
        t.add(&observe("Hey Anna!\nsee you", "Robin Ashgrove"));
        assert_eq!(suggest(&i, &t).unwrap().insert, "y Anna,");
        // learned top greeting takes one letter
        i.text = "S";
        i.caret = 1;
        for _ in 0..2 { t.add(&observe("Selam Anna,\nok", "Robin Ashgrove")); }
        assert_eq!(suggest(&i, &t).unwrap().insert, "elam Anna,");
        // json round trip, decay
        assert_eq!(Style::from_json(&s.to_json()), s);
        let mut big = Style::default();
        for _ in 0..500 { big.add(&Obs { greet: Some("Hi"), ..Obs::default() }); }
        assert!(big.greet["Hi"] <= 400);
        // full name sign-off
        let o = observe("Hi,\n\nok\n\nKind regards,\nRobin Ashgrove", "Robin Ashgrove");
        assert_eq!((o.greet, o.close, o.first_only), (Some("Hi"), Some("Kind regards"), Some(false)));
        assert_eq!(observe("Hiking is fun.\nRegards", "Robin Ashgrove").greet, None);
    }

    #[test]
    fn a_ghost_goes_stale_on_any_change() {
        let key = context_key("Anna <anna@example.com>", "Robin Ashgrove", "Hi ");
        let g = Ghost { at: 3, len: 3, insert: "Anna,".into(), full: "Hi Anna,".into(), kind: Kind::Greeting, key };
        assert!(g.current("Hi ", 3, false, key));
        assert!(!g.current("Hi ", 2, false, key), "caret moved");
        assert!(!g.current("Hi  ", 3, false, key), "text changed");
        assert!(!g.current("Hi ", 3, true, key), "a selection");
        // To or the sender changed, or a same-length edit elsewhere: stale
        assert!(!g.current("Hi ", 3, false, context_key("Ben <ben@example.com>", "Robin Ashgrove", "Hi ")), "To changed");
        assert!(!g.current("Hi ", 3, false, context_key("Anna <anna@example.com>", "Robin (work)", "Hi ")), "sender changed");
        assert!(!g.current("Ho ", 3, false, context_key("Anna <anna@example.com>", "Robin Ashgrove", "Ho ")), "same length, other text");
        assert_eq!(g.announce(), "Suggestion: Hi Anna, Tab to accept");
        assert_eq!(Ghost { insert: "nd regards,\nRobin".into(), full: "Kind regards,\nRobin".into(), ..g }.announce(), "Suggestion: Kind regards, Robin, Tab to accept");
    }

    #[test]
    fn a_learned_closing_keeps_its_own_letter_count() {
        let mut s = Style::default();
        for c in ["Thanks", "Cheers", "Best", "Sincerely"] {
            for _ in 0..5 { s.add(&Obs { close: Some(c), ..Obs::default() }); }
        }
        let mut i = input("", "");
        for t in ["Hi Anna,\n\nTh", "Hi Anna,\n\nCh", "Hi Anna,\n\nChe", "Hi Anna,\n\nBe", "Hi Anna,\n\nSi", "Hi Anna,\n\nKi"] {
            i.text = t;
            i.caret = t.len();
            let k = suggest(&i, &s).map(|g| g.insert);
            // "Ki" is Kind regards' own two letters, the others are sentence starts
            if t.ends_with("Ki") { assert!(k.is_some(), "{t}"); } else { assert_eq!(k, None, "{t}"); }
        }
        i.text = "Hi Anna,\n\nThan";
        i.caret = i.text.len();
        assert_eq!(suggest(&i, &s).map(|g| g.insert).as_deref(), Some("ks,\nRobin Ashgrove"));
    }

    #[test]
    fn below_the_quote_is_the_users_own_block_too() {
        let quote = "On Mon, Anna wrote:\n> Lunch at one?";
        let to = "Anna <anna@example.com>";
        // a reply written under the quote: the greeting at the start of that block
        let text = format!("{quote}\n\nHi ");
        let mut i = input(&text, to);
        i.quote = Some((0, quote.len()));
        assert_eq!(sug(&i).as_deref(), Some("Anna,"));
        // and the closing after its text
        let text2 = format!("{quote}\n\nHi Anna,\n\nYes.\n\nKi");
        let mut j = input(&text2, to);
        j.quote = Some((0, quote.len()));
        assert_eq!(sug(&j).as_deref(), Some("nd regards,\nRobin Ashgrove"));
        // a folded quote (start = end) with text below it
        let text3 = "Hi Anna,\n\nYes.\n\nKi";
        let mut k = input(text3, to);
        k.quote = Some((0, 0));
        assert_eq!(sug(&k).as_deref(), Some("nd regards,\nRobin Ashgrove"));
        // above the quote as before, and nothing inside it
        let text4 = format!("Hi \n{quote}");
        let mut l = input(&text4, to);
        l.caret = 3;
        l.quote = Some((4, text4.len()));
        assert_eq!(sug(&l).as_deref(), Some("Anna,"));
        l.caret = text4.find("\n> ").unwrap();
        assert_eq!(sug(&l), None);
        // what is learned: the user's text above and below
        let o = observe("\nHi Anna,\n\nYes.\n\nBest,\nRobin", "Robin Ashgrove");
        assert_eq!((o.greet, o.close, o.first_only), (Some("Hi"), Some("Best"), Some(true)));
    }

    #[test]
    fn the_signature_check_stops_at_the_quote() {
        // a forwarded message below carries "-- / Robin Ashgrove": it is not this message's signature
        let fwd = "---------- Forwarded message ---------\nFrom: Robin\n\nold text\n-- \nRobin Ashgrove";
        let text = format!("Hi Anna,\n\nSee below.\n\nKi\n\n{fwd}");
        let mut i = input(&text, "");
        i.caret = text.find("Ki").unwrap() + 2;
        i.quote = Some((text.find("----------").unwrap(), text.len()));
        i.signature = "Robin Ashgrove";
        assert_eq!(sug(&i).as_deref(), Some("nd regards,\nRobin Ashgrove"));
    }

    #[test]
    fn a_signature_under_the_quote_drops_the_name_line() {
        // the default reply: the closing above the quote, the signature under it
        let quote = "On Mon, Anna wrote:\n> Lunch at one?";
        let text = format!("Hi Anna,\n\nYes.\n\nKi\n\n{quote}\n\n-- \nRobin Ashgrove\nExample Studio");
        let mut i = input(&text, "");
        i.caret = text.find("Ki").unwrap() + 2;
        let qs = text.find("On Mon").unwrap();
        i.quote = Some((qs, qs + quote.len()));
        i.signature = "Robin Ashgrove\nExample Studio";
        assert_eq!(sug(&i).as_deref(), Some("nd regards,"));
        // the quote's own "Robin Ashgrove" is never taken for the signature
        let quote2 = "On Mon, Anna wrote:\n> -- \n> Robin Ashgrove";
        let text2 = format!("Hi Anna,\n\nYes.\n\nKi\n\n{quote2}");
        let mut j = input(&text2, "");
        j.caret = text2.find("Ki").unwrap() + 2;
        let qs2 = text2.find("On Mon").unwrap();
        j.quote = Some((qs2, text2.len()));
        j.signature = "Robin Ashgrove";
        assert_eq!(sug(&j).as_deref(), Some("nd regards,\nRobin Ashgrove"));
    }

    #[test]
    fn the_signature_is_not_learned_from() {
        let sig = "Robin Ashgrove\nExample Studio";
        // separator off, signature under the quote: own text = above + below the quote
        let own = "Hi Anna,\n\nYes.\n\nBest,\nRobin\n\nRobin Ashgrove\nExample Studio";
        assert_eq!(observe(own, "Robin Ashgrove").close, None, "the signature hides the closing");
        let o = observe_sent(own, "Robin Ashgrove", sig).unwrap();
        assert_eq!((o.greet, o.close, o.first_only), (Some("Hi"), Some("Best"), Some(true)));
        // with the separator, and the signature's lines spaced
        assert_eq!(without_signature("Best,\nRobin\n-- \nRobin Ashgrove\n\nExample Studio\nP.S.", sig), "Best,\nRobin\nP.S.");
        // a sign-off with the full name stays: only the signature's last place goes
        assert_eq!(without_signature("Best,\nRobin Ashgrove\n\nRobin Ashgrove\nExample Studio", sig), "Best,\nRobin Ashgrove\n");
        assert_eq!(without_signature("Best,\nRobin", ""), "Best,\nRobin");
        assert_eq!(without_signature("Best,\nRobin", sig), "Best,\nRobin");
    }

    #[test]
    fn merged_counts_are_kept_small_too() {
        let mut a = Style::default();
        let mut b = Style::default();
        for _ in 0..300 { a.add(&Obs { greet: Some("Hi"), ..Obs::default() }); b.add(&Obs { close: Some("Best"), ..Obs::default() }); }
        let m = a.merged(&b);
        let total: u32 = m.greet.values().chain(m.close.values()).sum::<u32>() + m.sign_first + m.sign_full;
        assert!(total <= 400, "{total}");
        assert_eq!(m.greet["Hi"], m.close["Best"], "the ratio stays");
    }

    #[test]
    fn a_scan_from_an_ended_session_merges_nothing() {
        let observations = || vec![(Obs { greet: Some("Hi"), ..Obs::default() }, Default::default())];
        let mut slot = None;
        merge_session(&mut slot, observations(), 3, 4);
        assert!(slot.is_none(), "the session it was read for ended");
        merge_session(&mut slot, observations(), 4, 4);
        assert_eq!(slot.as_ref().map(|s| s.style.greet["Hi"]), Some(1));
    }

    #[test]
    fn names_lose_invisible_characters_and_are_capped() {
        let f = |s: &str| parse_name(s).and_then(|n| n.first);
        assert_eq!(f("A\u{200B}nna Smith").as_deref(), Some("Anna"));
        assert_eq!(f("\u{202E}Anna\u{202C} Smith").as_deref(), Some("Anna"));
        assert_eq!(f("Anna\u{2066}\u{2069} Smith\u{FEFF}").as_deref(), Some("Anna"));
        let long = format!("{} Smith", "A".repeat(300));
        let first = f(&long).unwrap();
        assert_eq!(first.chars().count(), NAME_MAX);
        assert!(clean_name("Ann\u{0007}a").contains(' '), "a control is a space");
        let i = input("Hi ", "\"Ev\u{202E}il\" <evil@example.com>");
        assert!(sug(&i).is_none_or(|s| !s.contains('\u{202E}')));
    }

    #[test]
    fn the_users_own_addresses_are_not_greeted() {
        let own = vec!["Robin@Example.com".to_string()];
        assert_eq!(who("Robin <robin@example.com>, Anna <anna@example.com>", &[], &own),
            Who::People(vec![Name { title: None, first: Some("Anna".into()), last: None }]));
        assert_eq!(who("robin@example.com", &[], &own), Who::Nobody);
        // three addresses, one the user's own: two people, not "all"
        let mut i = input("Hi ", "robin@example.com, Anna <anna@example.com>, Ben <ben@example.com>");
        i.own = own.as_slice();
        assert_eq!(sug(&i).as_deref(), Some("Anna and Ben,"));
    }

    #[test]
    fn the_cheap_test_comes_first() {
        // very short prefixes are reserved for greetings and closings
        assert!(spot("Hel", 3, None).is_some());
        assert!(spot("Hi An", 5, None).is_some());
        assert!(spot("Ok", 2, None).is_none());
        assert!(spot("Hi Anna,\n\nThe plan", 18, None).is_some_and(|s| s.kind == Kind::Phrase));
        assert!(spot("Hi Anna,\n\nKi", 12, None).is_some_and(|s| s.kind == Kind::Closing));
        assert!(spot("Hi Anna,\n\nkind regards,", 23, None).is_some());
        assert!(spot("Hi\n\n-- \nRobin\nKi", 16, None).is_none(), "below the signature");
    }


    #[test]
    fn counts_are_merged_with_the_file_and_written_whole() {
        let dir = std::env::temp_dir().join(format!("mdmail-style-test-{}", std::process::id()));
        let p = dir.join("compose-style.json");
        let _ = std::fs::remove_dir_all(&dir);
        add_to_file(&p, &Obs { greet: Some("Hi"), ..Obs::default() }).unwrap();
        // another instance writes meanwhile: its count is kept
        let mut other = read_file(&p);
        other.add(&Obs { close: Some("Best"), ..Obs::default() });
        std::fs::write(&p, other.to_json().to_string()).unwrap();
        let s = add_to_file(&p, &Obs { greet: Some("Hi"), ..Obs::default() }).unwrap();
        assert_eq!((s.greet.get("Hi"), s.close.get("Best")), (Some(&2), Some(&1)));
        assert_eq!(read_file(&p), s);
        // no temporary file is left behind
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_and_body_markers_distinguish_accounts_with_the_same_id() {
        let login = "marker-scope-regression";
        let primary = crate::login_store::account_scope(login, "primary");
        let shared = crate::login_store::account_scope(login, "shared");
        let row = |preview: &str| json!({"id":"duplicate", "preview":preview, "from":[{"email":"mine@example.com"}]});
        let filter = json!({"inMailbox":"fixture"});
        let list = crate::listcache::key(&shared, &filter, None, true);
        crate::listcache::with(|c| c.put(list, crate::jmap::ListPage {emails:vec![row("shared preview")], ..Default::default()}, 0));
        crate::bodycache::with(|b| {
            b.put(&primary, "duplicate", row("primary"));
            b.put_prepared(&primary, "duplicate", std::sync::Arc::new(crate::Prepared { text:"primary body".into(), html:None, remote:false, sanitized:"".into() }));
        });
        let from = [("mine@example.com".into(), "Author".into())];
        let found = collect_cached(login, &from, &[], None, true, true);
        assert!(found.iter().any(|f| f.preview == "shared preview"));
        assert!(found.iter().any(|f| f.body.as_ref().is_some_and(|b| b.text.as_ref() == "primary body") && !f.greet_seen));
        crate::bodycache::with(|b| b.remove(&primary, "duplicate"));
    }

    #[test]
    fn cached_mail_is_read_once_and_credited_to_its_identity() {
        let id = format!("smart-test-{}", std::process::id());
        let scope = "account:smart-login\nshared-account";
        let other_scope = "account:smart-login-other\nshared-account";
        let m = json!({"id": id, "from": [{"name": "Deniz", "email": "deniz@work.example"}]});
        let prepared = std::sync::Arc::new(crate::Prepared { html: None, text: "Hi Anna,\n\nok\n\nCheers,\nDeniz".into(), remote: false, sanitized: "".into() });
        crate::bodycache::with(|b| { b.put(scope, &id, m.clone()); b.put_prepared(scope, &id, prepared);
            b.put(other_scope, &id, m.clone());
            b.put_prepared(other_scope, &id, std::sync::Arc::new(crate::Prepared { html: None, text: "Other login".into(), remote: false, sanitized: "".into() })); });
        let other = format!("{id}-not-mine");
        crate::bodycache::with(|b| {
            b.put(scope, &other, json!({"id": other, "from": [{"email": "someone@else.example"}]}));
            b.put_prepared(scope, &other, std::sync::Arc::new(crate::Prepared { html: None, text: "Hi,\n\nCheers,\nX".into(), remote: false, sanitized: "".into() }));
        });
        let ids = vec![("robin@example.com".to_string(), "Robin Ashgrove".to_string()), ("deniz@work.example".to_string(), "Deniz Yıldırım".to_string())];
        let found = collect_cached("smart-login", &ids, &[], None, true, true);
        let mine: Vec<&Found> = found.iter().filter(|f| f.body.as_ref().is_some_and(|p| p.text.ends_with("Deniz"))).collect();
        assert_eq!(mine.len(), 1);
        assert!(!found.iter().any(|f| f.body.as_ref().is_some_and(|p| p.text.as_ref() == "Other login")));
        assert_eq!(mine[0].sender, "Deniz Yıldırım");
        assert!(!found.iter().any(|f| f.body.as_ref().is_some_and(|p| p.text.ends_with("\nX"))), "not the user's");
        // read once: a second look finds nothing new
        assert!(collect_cached("smart-login", &ids, &[], None, true, true).iter().all(|f| !f.body.as_ref().is_some_and(|p| p.text.ends_with("Deniz"))));
        assert_eq!(sender_for("DENIZ@work.example", &ids), "Deniz Yıldırım");
        crate::bodycache::with(|b| { b.remove(scope, &id); b.remove(other_scope, &id); b.remove(scope, &other); });
    }

    #[test]
    fn tab_is_taken_only_while_a_suggestion_shows() {
        assert_eq!(key_act(true, Key::Tab, false), KeyAct::Take);
        assert_eq!(key_act(true, Key::Right, false), KeyAct::Take);
        assert_eq!(key_act(true, Key::Escape, false), KeyAct::Drop);
        assert_eq!(key_act(true, Key::Other, false), KeyAct::Pass);
        // Shift+Tab goes back, Shift+Right selects
        assert_eq!(key_act(true, Key::Tab, true), KeyAct::Pass);
        assert_eq!(key_act(true, Key::Right, true), KeyAct::Pass);
        // nothing shown: Tab moves the focus, Escape does what it always does
        for k in [Key::Tab, Key::Right, Key::Escape, Key::Other] { assert_eq!(key_act(false, k, false), KeyAct::Pass); }
    }

    #[test]
    fn title_case_keeps_mixed_case() {
        assert_eq!(title_case("anna"), "Anna");
        assert_eq!(title_case("O'NEIL"), "O'Neil");
        assert_eq!(title_case("DeShawn"), "DeShawn");
        assert_eq!(title_case("ŞEYMA"), "Şeyma");
    }
}

/// The suggestion in a real composer: made after an edit, taken as one undo step, dropped by a
/// caret move, a selection or the setting.
#[cfg(test)]
mod composer_tests {
    use super::*;
    use crate::ui::composer::Composer;

    fn composer(to: &str) -> Composer {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let o = crate::compose::Opening { to: to.into(), ..Default::default() };
        let mut c = Composer::new("New message", "", &o);
        c.from_override = Some(("Robin Ashgrove".into(), "robin@example.com".into()));
        c
    }

    #[test]
    fn review_42_02_rich_blockquotes_do_not_teach_the_composer() {
        use crate::rte::model::{Block, Doc, Kind};
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut quoted = Block::para("Niamh wrote a private phrase.");
        quoted.kind = Kind::Quote;
        crate::rte::set_doc(Doc { blocks: vec![Block::para("The meeting works."), quoted, Block::para("See you there.")] });
        let c = Composer::new("Reply", "", &Default::default());
        assert!(!c.own_text().contains("private phrase"));
        assert!(c.own_text().contains("See you there."));
    }

    #[test]
    fn review_42_03_marked_signature_is_excluded_even_if_its_plain_variant_differs() {
        use crate::rte::model::{Block, Doc};
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut signature = Block::para("Studio footer in the HTML signature");
        signature.signature = true;
        crate::rte::set_doc(Doc { blocks: vec![Block::para("The meeting works."), signature] });
        let c = Composer::new("New message", "", &Default::default());
        assert_eq!(c.own_text().trim(), "The meeting works.");
    }

    fn typed(c: &mut Composer, text: &str, on: bool) {
        c.body.set_text(text);
        c.body.set_caret(text.len());
        c.ghost_refresh(on, &[], &Style::default());
    }

    /// Typing at the end of the rich body (the default composer).
    fn typed_rich(c: &mut Composer, text: &str) {
        c.type_in_rich_body(text);
        c.ghost_refresh(true, &[], &Style::default());
    }

    #[test]
    fn tab_takes_the_greeting_as_one_undo_step() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut c = composer("Anna Smith <anna@example.com>");
        typed_rich(&mut c, "Hi ");
        assert_eq!(c.ghost_shown().map(|g| g.insert.as_str()), Some("Anna,"));
        assert!(c.ghost_take());
        assert_eq!(c.body.text(), "Hi Anna,");
        assert_eq!(c.body.caret().0, "Hi Anna,".len());
        assert!(c.body_dirty && c.ghost.is_none());
        assert!(c.undo_body());
        assert_eq!(c.body.text(), "Hi ");
        // nothing left to take: Tab is not the suggestion's
        assert!(!c.ghost_take());
    }

    #[test]
    fn a_short_reply_can_be_accepted_and_undone_in_the_rich_composer() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut c = composer("Anna Smith <anna@example.com>");
        let mut style = Style::default();
        for _ in 0..3 { style.add(&observe("Yes, the meeting works. See you there!", "Robin")); }
        c.type_in_rich_body("Yes, the ");
        c.ghost_refresh(true, &[], &style);
        assert_eq!(c.ghost_shown().map(|ghost| ghost.kind), Some(Kind::Reply));
        assert!(c.ghost_take());
        assert_eq!(c.body.text(), "Yes, the meeting works. See you there!");
        assert!(c.undo_body());
        assert_eq!(c.body.text(), "Yes, the ");
    }

    #[test]
    fn a_change_of_to_or_sender_makes_it_stale() {
        let mut c = composer("Anna Smith <anna@example.com>");
        typed(&mut c, "Hi ", true);
        assert!(c.ghost_shown().is_some());
        c.set_text(crate::ui::composer::Fld::To, "Ben Ito <ben@example.com>");
        assert!(c.ghost_shown().is_none(), "To changed");
        assert!(!c.ghost_take(), "and Tab is not taken");
        typed(&mut c, "Hi ", true);
        assert_eq!(c.ghost_shown().map(|g| g.insert.as_str()), Some("Ben,"));
        c.from_override = Some(("Deniz Yıldırım".into(), "deniz@example.com".into()));
        assert!(c.ghost_shown().is_none(), "sender changed");
        // the sender's own address in To is not greeted
        c.set_text(crate::ui::composer::Fld::To, "deniz@example.com, Ben Ito <ben@example.com>");
        typed(&mut c, "Hi ", true);
        assert_eq!(c.ghost_shown().map(|g| g.insert.as_str()), Some("Ben,"));
    }

    #[test]
    fn taken_then_undone_is_not_offered_again_there() {
        let _rich = crate::compose::RichEditorScope::enabled();
        let mut c = composer("Anna Smith <anna@example.com>");
        typed_rich(&mut c, "Hi ");
        assert!(c.ghost_take());
        assert!(c.undo_body());
        assert_eq!(c.body.text(), "Hi ");
        c.ghost_refresh(true, &[], &Style::default());
        assert!(c.ghost.is_none(), "the same suggestion at the same place");
        assert_eq!(key_act(c.ghost_shown().is_some(), Key::Tab, false), KeyAct::Pass, "Tab moves on");
        // elsewhere it is offered as usual
        typed_rich(&mut c, "Anna,\n\nok\n\nKi");
        assert!(c.ghost.is_some());
    }

    #[test]
    fn a_reply_written_under_the_quote() {
        let _text_area = crate::ui::composer::quotes_on_text_area();
        use crate::rte::model::{Block, Doc, Kind as BKind};
        let mut d = Doc { blocks: vec![Block::para(""), Block::para("On Mon 2 Mar 2026, 09:00, Anna <anna@example.com> wrote:"),
            Block::new(BKind::Quoted { html: "<p>Lunch at one?</p>".into(), text: "Lunch at one?".into(), open: true, cite: true })] };
        d.fix();
        crate::rte::set_doc(d);
        let o = crate::compose::Opening { to: "Anna Smith <anna@example.com>".into(), ..Default::default() };
        let mut c = Composer::new("Reply", "m1", &o);
        c.from_override = Some(("Robin Ashgrove".into(), "robin@example.com".into()));
        let text = format!("{}\n\nHi ", c.body.text());
        c.body.set_text(&text);
        c.body.set_caret(text.len());
        c.track_quote();
        c.ghost_refresh(true, &[], &Style::default());
        assert_eq!(c.ghost_shown().map(|g| g.insert.as_str()), Some("Anna,"));
        assert!(c.ghost_take());
        let text = format!("{}\n\nYes.\n\nBest,\nRobin", c.body.text());
        c.body.set_text(&text);
        c.track_quote();
        // what is learned is the user's own text, under the quote
        let own = c.own_text();
        assert!(!own.contains("Lunch at one?"), "{own:?}");
        let o = observe(&own, "Robin Ashgrove");
        assert_eq!((o.greet, o.close, o.first_only), (Some("Hi"), Some("Best"), Some(true)));
    }

    #[test]
    fn the_sign_off_brings_the_sender_and_a_move_drops_it() {
        let mut c = composer("Anna Smith <anna@example.com>");
        typed(&mut c, "Hi Anna,\n\nSee you there.\n\nKi", true);
        assert_eq!(c.ghost_shown().map(|g| g.insert.as_str()), Some("nd regards,\nRobin Ashgrove"));
        assert_eq!(c.ghost_shown().map(|g| g.announce()).as_deref(), Some("Suggestion: Kind regards, Robin Ashgrove, Tab to accept"));
        // the caret moved: it is not shown and cannot be taken
        c.body.set_caret(3);
        assert!(c.ghost_shown().is_none());
        assert!(!c.ghost_take());
        // a selection: none made
        typed(&mut c, "Hi ", true);
        c.body.select_range(0..2);
        c.ghost_refresh(true, &[], &Style::default());
        assert!(c.ghost.is_none());
        // the setting off: none made
        typed(&mut c, "Hi ", false);
        assert!(c.ghost.is_none());
        // the identity changed: the sign-off follows it
        c.from_override = Some(("Deniz Yıldırım".into(), "deniz@example.com".into()));
        typed(&mut c, "Hi Anna,\n\nok\n\nSay", true);
        assert_eq!(c.ghost_shown().map(|g| g.insert.as_str()), Some("gılarımla,\nDeniz Yıldırım"));
    }
}

/// The ghost drawn offscreen against the text it stands for, pixel for pixel, at the display
/// scales Windows offers most and with either caret shape.
#[cfg(test)]
mod ghost_pixels {
    use super::{key_act, Key, KeyAct};
    use crate::ui::composer::{draw_ghost, BODY_LINE};
    use mdshared_ui::gfx::{Face, Gfx, Painter, Rect, Rgb};
    use mdshared_ui::textarea::{Area, AreaColors, TextArea};

    const SIZE: f32 = 14.0;
    const W: f32 = 420.0;
    const H: f32 = 190.0;

    #[derive(Clone, Copy, PartialEq)]
    pub(super) enum How { Reference, New, Old }

    fn colors(text: Rgb, ghost: Rgb) -> AreaColors {
        AreaColors { text, placeholder: ghost, selection: ghost, caret: text, found: ghost, found_current: ghost }
    }

    #[test]
    fn review_42_09_fully_clipped_ghost_cannot_take_tab() {
        let inner = Rect::new(0.0, 0.0, 100.0, 16.0);
        let mut bmp = mdshared_text::Bitmap::new(100, 16);
        let mut gfx = Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let visible = draw_ghost(&mut p, inner, 14.0, inner, 100.0, "Yes", ", sure", &colors([0, 0, 0], [96, 96, 96]));
        assert_eq!(key_act(visible, Key::Tab, false), KeyAct::Pass);
    }

    /// The previous placement (v29-smart 819592e and before): `Painter::text` centred on the
    /// caret's middle, after the caret's width.
    fn old_ghost(p: &mut Painter, inner: Rect, cr: Rect, shown: &str, ink: Rgb) {
        let line_h = SIZE * BODY_LINE;
        let cy0 = cr.y + cr.h / 2.0;
        let clip = p.clip(inner);
        for (i, part) in shown.split('\n').enumerate() {
            let (gx, cy) = if i == 0 { (cr.x + cr.w.max(1.0), cy0) } else { (inner.x, cy0 + i as f32 * line_h) };
            if !part.is_empty() { p.text(Face::Ui, SIZE, gx, cy, part, ink, (inner.right() - gx).max(0.0)); }
        }
        p.restore(clip);
    }

    /// The body as the composer draws it (`typed`, caret at its end) and the ghost `ghost` after
    /// it, or (`Reference`) the body holding `typed` + `ghost` with the ghost's part in the ghost's
    /// ink.
    pub(super) fn render(scale: f32, bg: Rgb, ink: Rgb, gink: Rgb, typed: &str, ghost: &str, how: How) -> mdshared_text::Bitmap {
        let mut bmp = mdshared_text::Bitmap::new((W * scale).ceil() as u32, (H * scale).ceil() as u32);
        bmp.clear(bg);
        let mut gfx = Gfx::new();
        {
            let mut p = Painter::new(&mut bmp, &mut gfx, scale);
            let inner = Rect::new(20.0, 16.0, W - 40.0, H - 24.0);
            let area = Area::new(inner, Face::Ui, SIZE, scale);
            if how == How::Reference {
                // the typed part in the text's ink, then the accepted part drawn over it alone in
                // the ghost's ink: the same text area, so the same layout as the accepted line
                let full = format!("{typed}{ghost}");
                let mut ta = TextArea::with_text(&full).line_height(BODY_LINE);
                ta.set_caret(0);
                let mut cut = TextArea::with_text(typed).line_height(BODY_LINE);
                cut.set_caret(0);
                // draw the whole line in the ghost's ink, then the typed part in the text's ink
                ta.draw(&mut p, area, &colors(gink, gink), false, false);
                if ink != gink {
                    // the typed glyphs over it (the ghost's ink under them is covered at full ink)
                    cut.draw(&mut p, area, &colors(ink, gink), false, false);
                }
            } else {
                let mut ta = TextArea::with_text(typed).line_height(BODY_LINE);
                ta.set_caret(typed.len());
                let caret = ta.draw(&mut p, area, &colors(ink, gink), true, false).expect("a caret");
                let line = ta.caret_line_box(p.gfx, area).expect("a caret line");
                match how {
                    How::New => {
                        let prefix = &typed[typed.rfind('\n').map_or(0, |i| i + 1)..];
                        draw_ghost(&mut p, inner, SIZE, line, caret.x, prefix, ghost, &colors(ink, gink));
                    }
                    _ => old_ghost(&mut p, inner, Rect::new(caret.x, line.y, caret.w, line.h), ghost, gink),
                }
            }
        }
        bmp
    }

    /// Pixels of `a` and `b` that differ, leaving out those the typed text alone also inks
    /// (`typed`: where a typed glyph reaches over the boundary, like the tail of a "y" under the
    /// "g" after it, the two glyphs share pixels and the ghost's ink lies over the typed ink).
    fn differing(a: &mdshared_text::Bitmap, b: &mdshared_text::Bitmap, typed: &mdshared_text::Bitmap, bg: Rgb) -> usize {
        let px = |m: &mdshared_text::Bitmap, i: usize| [m.pixels[i * 4], m.pixels[i * 4 + 1], m.pixels[i * 4 + 2]];
        (0..a.pixels.len() / 4).filter(|&i| {
            let (x, y) = (px(a, i), px(b, i));
            let off = x.iter().zip(y.iter()).any(|(p, q)| p.abs_diff(*q) > 2);
            let t = px(typed, i);
            let typed_ink = t.iter().zip([bg[2], bg[1], bg[0]].iter()).any(|(p, q)| p.abs_diff(*q) > 2);
            off && !typed_ink
        }).count()
    }

    const CASES: [(&str, &str); 6] = [
        ("H", "i Nimrod,"),
        ("Hi ", "Ada,"),
        ("Hi Ada,\n\nThe plan works.\n\nKi", "nd regards,\nRobin Ashgrove"),
        ("Good m", "orning Ayşe and İrem,"),
        ("Tamam.\n\nSay", "gılarımla,\nDeniz Yıldırım"),
        // a long paragraph: the caret on its second line, the suggestion wrapping on with it
        ("Thanks for the notes from Thursday, they cover everything we talked about and a bit more, Ki", "nd regards, and see you all on Monday morning at the usual place,\nRobin Ashgrove"),
    ];

    #[test]
    fn the_ghost_is_drawn_where_its_text_goes() {
        let (bg, ink) = ([251, 251, 251], [27, 27, 27]);
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            for (typed, ghost) in CASES {
                // one ink for both, so taking the suggestion changes nothing on screen
                let want = render(scale, bg, ink, ink, typed, ghost, How::Reference);
                let got = render(scale, bg, ink, ink, typed, ghost, How::New);
                let alone = render(scale, bg, ink, ink, typed, "", How::New);
                let n = differing(&want, &got, &alone, bg);
                assert_eq!(n, 0, "{n} pixels differ at {scale}x, {typed:?} + {ghost:?}");
            }
        }
    }

    #[test]
    fn the_old_placement_was_off() {
        // what the owner saw: the previous drawing differs from the accepted text at 100%
        let (bg, ink) = ([251, 251, 251], [27, 27, 27]);
        let want = render(1.0, bg, ink, ink, "H", "i Nimrod,", How::Reference);
        let old = render(1.0, bg, ink, ink, "H", "i Nimrod,", How::Old);
        let alone = render(1.0, bg, ink, ink, "H", "", How::New);
        assert!(differing(&want, &old, &alone, bg) > 0);
    }

    /// Writes before/after/reference crops for review (`MDMAIL_ALIGN_OUT`): not run by default.
    #[test]
    #[ignore]
    fn dump_align_crops() {
        let Ok(dir) = std::env::var("MDMAIL_ALIGN_OUT") else { return };
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (theme, bg, ink, gink) in [("light", [251, 251, 251], [27, 27, 27], [92, 92, 92]), ("dark", [32, 32, 32], [230, 230, 230], [163, 163, 163])] {
            for scale in [1.0f32, 1.25, 1.5] {
                for (k, (typed, ghost)) in CASES.iter().enumerate() {
                    for (name, how) in [("accepted", How::Reference), ("before", How::Old), ("after", How::New)] {
                        let b = render(scale, bg, ink, gink, typed, ghost, how);
                        b.write_png(&dir.join(format!("{theme}-{}-{k}-{name}.png", (scale * 100.0) as u32))).unwrap();
                        // one ink: what the equality test compares
                        let b = render(scale, bg, ink, ink, typed, ghost, how);
                        b.write_png(&dir.join(format!("{theme}-{}-{k}-{name}-same.png", (scale * 100.0) as u32))).unwrap();
                    }
                }
            }
        }
    }
}
