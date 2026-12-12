//! Spell checking with the Windows spell checker (ISpellChecker, the engine Edge and
//! WebView2 use) or with Hunspell on Linux, in the writing language from settings.
//! The composer's spelling worker keeps results outside the edit in its cached snapshot.
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::sync::{LazyLock, Mutex, atomic::{AtomicU64, Ordering}};
use unicode_segmentation::UnicodeSegmentation;

/// Language tag for the `writingLanguage` setting ("auto" = the Windows user locale).
pub fn language_tag(pref: &str, user_locale: &str) -> String {
    match pref {
        "en" => "en-US".into(),
        "de" => "de-DE".into(),
        "fr" => "fr-FR".into(),
        "es" => "es-ES".into(),
        "tr" => "tr-TR".into(),
        "" | "auto" => if user_locale.is_empty() { "en-US".into() } else { user_locale.into() },
        other => other.into(),
    }
}

/// Byte ranges of UTF-16 ranges in `text`.
pub fn utf16_to_bytes(text: &str, ranges: &[(u32, u32)]) -> Vec<(usize, usize)> {
    let mut map = Vec::with_capacity(text.len() + 1); // utf16 index -> byte offset
    for (b, c) in text.char_indices() { for _ in 0..c.len_utf16() { map.push(b); } }
    map.push(text.len());
    ranges.iter().filter_map(|&(s, l)| {
        let (s, e) = (s as usize, (s + l) as usize);
        (e < map.len() && s < e).then(|| (map[s], map[e]))
    }).collect()
}

/// Words the checker should not flag: URLs, e-mail addresses, words with digits.
pub fn skip_word(w: &str) -> bool {
    w.contains("://") || w.contains('@') || w.starts_with("www.") || w.chars().any(|c| c.is_ascii_digit()) || w.chars().count() < 2
}

/// The whitespace-delimited token around byte range (s, e) of `text`.
fn token(text: &str, s: usize, e: usize) -> &str {
    let a = text[..s].rfind(char::is_whitespace).map(|i| i + text[i..].chars().next().unwrap().len_utf8()).unwrap_or(0);
    let b = text[e..].find(char::is_whitespace).map(|i| e + i).unwrap_or(text.len());
    &text[a..b]
}

#[cfg(windows)]
mod sys {
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::Globalization::*;
    use windows::Win32::System::Com::*;

    pub struct Checker(ISpellChecker);

    pub fn user_locale() -> String {
        let mut buf = [0u16; 85];
        let n = unsafe { GetUserDefaultLocaleName(&mut buf) };
        if n <= 1 { return String::new(); }
        String::from_utf16_lossy(&buf[..n as usize - 1])
    }

    /// Keeps COM loaded for the rest of the process (a reference on the MTA, never released).
    /// While a checker is alive, a thread without COM that asks for a WinRT factory
    /// (iana-time-zone's Calendar, behind `platform::local_tz`) gets it without taking a COM
    /// reference of its own (windows-core only pins the MTA when the call fails as
    /// uninitialized), and windows-core caches that factory in a static. When the thread that
    /// created the checker was the process's only apartment and ends, COM unloads
    /// Windows.Globalization.dll and the next time zone lookup calls into unmapped memory
    /// (STATUS_ACCESS_VIOLATION). The app's UI thread lives as long as the app, a test thread
    /// does not.
    fn keep_com_loaded() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| { let _ = unsafe { CoIncrementMTAUsage() }; });
    }

    pub fn create(tag: &str) -> Option<Checker> {
        keep_com_loaded();
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let f: ISpellCheckerFactory = CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let mut tag = tag.to_string();
            if !f.IsSupported(&HSTRING::from(&tag)).ok()?.as_bool() {
                // "de-AT" -> any supported "de-*", else English
                let base = tag.split('-').next().unwrap_or("en").to_string();
                let cand = [format!("{base}-{}", base.to_uppercase()), "en-US".to_string()];
                tag = cand.into_iter().find(|t| f.IsSupported(&HSTRING::from(t)).is_ok_and(|b| b.as_bool()))?;
            }
            f.CreateSpellChecker(&HSTRING::from(&tag)).ok().map(Checker)
        }
    }

    unsafe fn take(p: PWSTR) -> String {
        if p.is_null() { return String::new(); }
        let s = unsafe { p.to_string().unwrap_or_default() };
        unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
        s
    }

    impl Checker {
        /// UTF-16 (start, length) of the misspelled words.
        pub fn check(&self, text: &str) -> Vec<(u32, u32)> {
            let mut out = vec![];
            unsafe {
                let Ok(errs) = self.0.Check(&HSTRING::from(text)) else { return out };
                loop {
                    let mut e: Option<ISpellingError> = None;
                    if errs.Next(&mut e) != windows::Win32::Foundation::S_OK { break; }
                    let Some(e) = e else { break };
                    // CORRECTIVE_ACTION_DELETE marks repeated words: not a spelling mistake
                    if e.CorrectiveAction().is_ok_and(|a| a == CORRECTIVE_ACTION_DELETE) { continue; }
                    if let (Ok(s), Ok(l)) = (e.StartIndex(), e.Length()) { out.push((s, l)); }
                }
            }
            out
        }

        pub fn suggest(&self, word: &str) -> Vec<String> {
            let mut out = vec![];
            unsafe {
                let Ok(en) = self.0.Suggest(&HSTRING::from(word)) else { return out };
                loop {
                    let mut item = [PWSTR::null()];
                    let mut got = 0u32;
                    let hr = en.Next(&mut item, Some(&mut got));
                    if hr != windows::Win32::Foundation::S_OK || got == 0 { break; }
                    let s = take(item[0]);
                    if !s.is_empty() && s != word { out.push(s); }
                    if out.len() >= 6 { break; }
                }
            }
            out
        }

        pub fn add(&self, word: &str) { unsafe { let _ = self.0.Add(&HSTRING::from(word)); } }
        pub fn ignore(&self, word: &str) { unsafe { let _ = self.0.Ignore(&HSTRING::from(word)); } }
    }
}

// Linux: hunspell through the platform layer (nothing underlined without it)
#[cfg(not(windows))]
mod sys {
    pub use crate::platform::hunspell::{create, user_locale, Checker};
}

struct State {
    config: Option<(bool, String, String)>,
    revision: u64,
    checker: Option<(String, Option<sys::Checker>)>,
}

thread_local! {
    static ST: RefCell<State> = const { RefCell::new(State { config: None, revision: 0, checker: None }) };
}

static IGNORED: LazyLock<Mutex<HashSet<(String, String)>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
static DICTIONARY_CHANGE: AtomicU64 = AtomicU64::new(0);

pub(crate) const LEARNED_NAMES: &str = "spellingLearnedNames";
pub(crate) const NAME_LIMIT: usize = 1024;
const NAME_MIN_USES: u64 = 3;
const NAME_BYTES: usize = 96;
pub(crate) type Names = HashSet<String>;
pub(crate) type NameCounts = BTreeMap<String, u32>;

fn name_char(c: char) -> bool {
    use icu_properties::{props::{GeneralCategory, GeneralCategoryGroup}, CodePointMapData};
    c.is_alphabetic()
        || (!c.is_ascii() && GeneralCategoryGroup::Mark.contains(CodePointMapData::<GeneralCategory>::new().get(c)))
}

fn name_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !name_char(c) && !matches!(c, '\'' | '’' | '-'))
        .map(|word| word.trim_matches(['\'', '’', '-']))
        .filter(|word| word.len() <= NAME_BYTES && word.chars().filter(|c| c.is_alphabetic()).take(2).count() == 2)
}

fn name_key(word: &str) -> String {
    let normal = icu_normalizer::ComposingNormalizerBorrowed::new_nfc().normalize(word);
    crate::smart_compose::fold(&normal).replace('’', "'")
}

fn valid_name(key: &str) -> bool {
    key.len() <= NAME_BYTES && key.chars().filter(|c| c.is_alphabetic()).take(2).count() == 2
        && key.split(['\'', '-']).all(|part| part.starts_with(char::is_alphabetic) && part.chars().all(name_char))
        && name_key(key) == key
}

pub(crate) fn add_display_name(names: &mut Names, display: &str) {
    if display.contains('@') { return; }
    for word in name_words(display) {
        let key = name_key(word);
        if !valid_name(&key) { continue; }
        names.extend(key.split(['\'', '-']).filter(|part| valid_name(part)).map(str::to_string));
        names.insert(key);
    }
}

pub(crate) fn add_recipient_names(names: &mut Names, recipients: &str) {
    for recipient in crate::recipients::parse_list(recipients) {
        if let Some(members) = recipient.group {
            for member in members { add_display_name(names, &member.name); }
        } else if recipient.name.is_empty() {
            if let Some(name) = crate::smart_compose::first_from_address(&recipient.email) {
                add_display_name(names, &name);
            }
        } else {
            add_display_name(names, &recipient.name);
        }
    }
}

/// Read the reply attribution and forward headers, also inside older nested quotes.
pub(crate) fn add_quoted_senders(names: &mut Names, text: &str) {
    static AFTER_TIME: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\b\d{1,2}:\d{2}(?::\d{2})?(?:\s*(?i:am|pm))?(?:,\s*|\s+)(\D.*)$").unwrap()
    });
    for line in text.lines() {
        let line = line.trim_start_matches(|c: char| c == '>' || c.is_whitespace()).trim_end();
        let mailbox = if let Some(from) = line.strip_prefix("From:") {
            from.trim()
        } else if let Some(attribution) = line.strip_prefix("On ").and_then(|line| line.strip_suffix(" wrote:")) {
            // Preserve commas in the name when a timestamp identifies its start.
            AFTER_TIME.captures(attribution).and_then(|m| m.get(1)).map(|m| m.as_str())
                .or_else(|| attribution.rsplit_once(", ").map(|(_, sender)| sender)).unwrap_or("")
        } else {
            continue;
        };
        if mailbox.contains('@') {
            let (display, address) = crate::recipients::split_mailbox(mailbox);
            if display.is_empty() {
                if let Some(name) = crate::smart_compose::first_from_address(&address) { add_display_name(names, &name); }
            } else {
                add_display_name(names, &display);
            }
        } else {
            add_display_name(names, mailbox);
        }
    }
}

/// A plain body can contain arbitrary header-like text. Only quote-marked lines count.
pub(crate) fn add_marked_quoted_senders(names: &mut Names, text: &str) {
    for line in text.lines().filter(|line| line.trim_start().starts_with('>')) {
        add_quoted_senders(names, line);
    }
}

pub(crate) fn document_quote_blocks(doc: &super::model::Doc) -> impl Iterator<Item = (usize, &super::model::Block)> {
    use super::model::Kind;
    let island = super::quote::quote_blocks(&doc.blocks);
    doc.blocks.iter().enumerate().filter(move |(index, block)| {
        matches!(block.kind, Kind::Quote | Kind::Quoted { .. })
            || island.is_some_and(|(lead, quote)| (lead..quote).contains(index))
    })
}

pub(crate) fn document_quote_regions(doc: &super::model::Doc) -> impl Iterator<Item = String> + '_ {
    document_quote_blocks(doc).map(|(_, block)| match &block.kind {
        super::model::Kind::Quoted { text, .. } => text.clone(),
        _ => block.text(),
    })
}

pub(crate) fn add_document_quoted_senders(names: &mut Names, doc: &super::model::Doc) {
    for text in document_quote_regions(doc) { add_quoted_senders(names, &text); }
    for block in &doc.blocks { add_marked_quoted_senders(names, &block.text()); }
}

/// Count a capitalised word at most once in a sent message, before its quote or signature.
pub(crate) fn observe_names(text: &str) -> Names {
    observe_names_with_known(text, &Names::new())
}

pub(crate) fn observe_names_with_known(text: &str, known: &Names) -> Names {
    let mut names = Names::new();
    for line in crate::smart_compose::own_part(crate::smart_compose::learning_sample(text)) {
        for sentence in line.unicode_sentences() {
            let mut has_word_before = false;
            for token in sentence.split_whitespace() {
                for word in name_words(token) {
                    if !skip_word(token) && word.starts_with(char::is_uppercase)
                        && (has_word_before || known.contains(&name_key(word))) {
                        add_display_name(&mut names, word);
                    }
                    has_word_before = true;
                }
                // A one-letter pronoun such as "I" can still precede a name.
                has_word_before |= token.chars().any(char::is_alphabetic);
            }
        }
    }
    names
}

pub(crate) fn count_names(counts: &mut NameCounts, words: &Names) {
    count_name_batch(counts, [words]);
}

pub(crate) fn count_name_batch<'a>(counts: &mut NameCounts, observations: impl IntoIterator<Item = &'a Names>) {
    for words in observations {
        for word in words.iter().filter(|word| valid_name(word)) {
            let count = counts.entry(word.clone()).or_default();
            *count = count.saturating_add(1);
        }
    }
    crate::smart_compose::retain_frequent(counts, NAME_LIMIT, true);
}

fn name_count(key: &str, value: &serde_json::Value) -> Option<u32> {
    let count = u32::try_from(value.as_u64()?).ok()?;
    (count > 0 && valid_name(key)).then_some(count)
}

pub(crate) fn bounded_names(value: &serde_json::Value) -> NameCounts {
    let mut counts: NameCounts = value.as_object().into_iter().flatten()
        .filter_map(|(key, value)| Some((key.clone(), name_count(key, value)?))).collect();
    crate::smart_compose::retain_frequent(&mut counts, NAME_LIMIT, false);
    counts
}

pub(crate) fn valid_learned_names(value: &serde_json::Value) -> bool {
    value.as_object().is_some_and(|names| names.len() <= NAME_LIMIT
        && names.iter().all(|(key, count)| name_count(key, count).is_some()))
}

pub(crate) fn learn_names(words: &Names, cached: &NameCounts) {
    if words.is_empty() && cached.is_empty() { return; }
    let changed = crate::settings::with_live(|prefs| {
        let mut counts = prefs.prefs.get(LEARNED_NAMES).map(bounded_names).unwrap_or_default();
        for (key, count) in cached.iter().filter(|(key, _)| valid_name(key)) {
            let saved = counts.entry(key.clone()).or_default();
            *saved = (*saved).max(*count);
        }
        count_names(&mut counts, words);
        let next = serde_json::json!(counts);
        if prefs.prefs.get(LEARNED_NAMES) == Some(&next) { return false; }
        prefs.prefs.insert(LEARNED_NAMES.into(), next);
        prefs.save();
        true
    });
    if changed { reload(); }
}

fn config(st: &mut State) -> (bool, String) {
    let on = crate::settings::bool_pref("spellCheck", true);
    let language = crate::settings::str_pref("writingLanguage", "auto");
    if st.config.as_ref().is_none_or(|(enabled, pref, _)| *enabled != on || *pref != language) {
        let tag = language_tag(&language, &sys::user_locale());
        st.config = Some((on, language, tag));
        st.revision = st.revision.wrapping_add(1);
    }
    (on, st.config.as_ref().unwrap().2.clone())
}

fn with_checker<R>(f: impl FnOnce(&sys::Checker) -> R) -> Option<R> {
    ST.with(|s| {
        let mut st = s.borrow_mut();
        let (on, tag) = config(&mut st);
        if !on { return None; }
        if st.checker.as_ref().is_none_or(|(t, _)| *t != tag) {
            st.checker = Some((tag.clone(), sys::create(&tag)));
        }
        let c = st.checker.as_ref()?.1.as_ref()?;
        Some(f(c))
    })
}

/// Settings changed: re-read them on the next check.
pub fn reload() { DICTIONARY_CHANGE.fetch_add(1, Ordering::Relaxed); }

pub fn revision() -> (u64, u64) {
    ST.with(|s| {
        let mut st = s.borrow_mut();
        config(&mut st);
        (st.revision, DICTIONARY_CHANGE.load(Ordering::Relaxed))
    })
}

/// Misspelled words of a paragraph as byte ranges (empty when spell checking is off).
pub fn misspelled(text: &str, names: &Names) -> Vec<(usize, usize)> {
    if text.trim().is_empty() { return vec![]; }
    let hits = with_checker(|c| utf16_to_bytes(text, &c.check(text))).unwrap_or_default();
    if hits.is_empty() { return hits; }
    let prefs = crate::settings::snapshot();
    ST.with(|s| {
        let st = s.borrow();
        let Some((_, _, lang)) = st.config.as_ref() else { return Vec::new() };
        let added = prefs.get("spellingDictionary").and_then(|v| v.get(lang));
        let ignored = IGNORED.lock().unwrap_or_else(|e| e.into_inner());
        filter_hits(text, hits, names, prefs.get(LEARNED_NAMES), added, &ignored, lang)
    })
}

fn filter_hits(text: &str, hits: Vec<(usize, usize)>, names: &Names, learned: Option<&serde_json::Value>,
    added: Option<&serde_json::Value>, ignored: &HashSet<(String, String)>, lang: &str) -> Vec<(usize, usize)> {
    hits.into_iter().filter(|&(a, b)| {
        if a >= b || skip_word(token(text, a, b)) { return false; }
        let word = &text[a..b];
        let lower = word.to_lowercase();
        let name = name_key(word);
        let known = |name: &str| names.contains(name) || learned.and_then(|v| v.get(name))
            .and_then(serde_json::Value::as_u64).is_some_and(|count| count >= NAME_MIN_USES);
        !known(&name) && !name.rsplit_once('\'').is_some_and(|(base, suffix)| {
            let recognized = matches!(suffix, "s" | "a" | "e" | "ya" | "ye" | "i" | "u" | "ü" | "yi" | "yu" | "yü"
                | "da" | "de" | "ta" | "te" | "dan" | "den" | "tan" | "ten" | "in" | "un" | "ün" | "nin" | "nun" | "nün");
            (recognized || (suffix.is_empty() && base.ends_with('s'))) && known(base)
        })
            && !ignored.contains(&(lang.to_string(), lower.clone()))
            && added.and_then(|v| v.get(&lower)).is_none()
    }).collect()
}

pub fn suggestions(word: &str) -> Vec<String> { with_checker(|c| c.suggest(word)).unwrap_or_default() }
/// Use the mdmail profile's dictionary so an edit does not change other applications.
pub fn add(word: &str) {
    let (_, lang) = ST.with(|s| config(&mut s.borrow_mut()));
    crate::settings::update_pref("spellingDictionary", |old| {
        let mut dict = old.filter(|v| v.is_object()).cloned().unwrap_or_else(|| serde_json::json!({}));
        if !dict[&lang].is_object() { dict[&lang] = serde_json::json!({}); }
        dict[&lang][word.to_lowercase()] = serde_json::Value::Bool(true);
        dict
    });
    reload();
}

pub fn ignore(word: &str) {
    let (_, lang) = ST.with(|s| config(&mut s.borrow_mut()));
    IGNORED.lock().unwrap_or_else(|e| e.into_inner()).insert((lang, word.to_lowercase()));
    reload();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_42_10_sentence_initial_typos_are_not_name_evidence() {
        let names = observe_names("Recieve the parcel. Recieve it again. Please ask İrem about the parcel.\nJöhn helped.");
        assert!(names.contains("irem"));
        assert!(!names.contains("recieve") && !names.contains("jöhn"));
    }

    #[test]
    fn review_42_low_possessive_splits_only_a_known_suffix_from_the_right() {
        let names = ["o'neill".into(), "neill".into()].into_iter().collect();
        let kept = |text: &str| filter_hits(text, vec![(0, text.len())], &names, None, None, &HashSet::new(), "en-US");
        assert!(kept("O’Neill’s").is_empty());
        assert_eq!(kept("Neill'xyz"), [(0, "Neill'xyz".len())]);
    }

    #[test]
    fn review_42_low_invalid_normalised_components_are_not_saved() {
        let bad = "anna--maria".to_string();
        let mut counts = NameCounts::new();
        count_names(&mut counts, &[bad.clone()].into_iter().collect());
        assert!(counts.is_empty());
        assert!(!valid_learned_names(&serde_json::json!({bad: 3})));
    }

    #[test]
    fn names_filter_checker_hits_alongside_the_dictionary_and_ignore_list() {
        let mut names = Names::new();
        add_recipient_names(&mut names, "Niamh Ó Briain <niamh@example.test>, Jędrzej <j@example.test>");
        add_display_name(&mut names, "Aïssatou D’Arcy");
        add_quoted_senders(&mut names, "On Mon 2 Mar 2026, 09:00, Szczęsny, Małgorzata <m@example.test> wrote:\n> From: İrem Şahin <i@example.test>\n> On Mon, Ximena wrote:");
        let words = ["Niamh's", "Briain", "Jędrzej", "Ai\u{308}ssatou", "D'Arcy", "Szczęsny", "Małgorzata", "İrem", "Şahin", "Ximena",
            "Eilidh", "Yzabel", "Localword", "Ignoreword", "mispelled"];
        let text = words.join(" ");
        let hits = words.iter().map(|word| { let start = text.find(word).unwrap(); (start, start + word.len()) }).collect();
        let learned = serde_json::json!({"eilidh":3, "yzabel":2});
        let dict = serde_json::json!({"localword":true});
        let ignored = [("en-US".into(), "ignoreword".into())].into_iter().collect();
        let actual = filter_hits(&text, hits, &names, Some(&learned), Some(&dict), &ignored, "en-US");
        assert_eq!(actual.iter().map(|&(start, end)| &text[start..end]).collect::<Vec<_>>(), ["Yzabel", "mispelled"]);
    }

    #[test]
    fn names_get_one_count_per_sent_message_and_exclude_quotes_and_addresses() {
        let text = "I asked Ximena about İrem and Ximena. Write to Someone@example.test.\nOn Tue, Qarl wrote:\n> Another Name";
        let words = observe_names(text);
        assert!(words.contains("ximena") && words.contains("irem"));
        for excluded in ["someone", "qarl", "name", "asked"] { assert!(!words.contains(excluded)); }
        let mut counts = NameCounts::new();
        count_names(&mut counts, &words);
        assert_eq!(counts["ximena"], 1);
        count_names(&mut counts, &words);
        count_names(&mut counts, &words);
        assert_eq!(counts["ximena"], 3);
        let json = serde_json::json!(counts);
        assert!(valid_learned_names(&json));
        assert_eq!(bounded_names(&json), counts);
        assert!(!valid_learned_names(&serde_json::json!({"not a name": 20, "irem": true})));
    }

    #[test]
    fn tags() {
        assert_eq!(language_tag("de", "en-GB"), "de-DE");
        assert_eq!(language_tag("auto", "en-GB"), "en-GB");
        assert_eq!(language_tag("auto", ""), "en-US");
    }

    #[test]
    fn utf16_ranges() {
        // "é" is 2 bytes / 1 unit, "😀" 4 bytes / 2 units
        let t = "é 😀 wrng";
        assert_eq!(utf16_to_bytes(t, &[(5, 4)]), vec![(t.len() - 4, t.len())]);
        assert_eq!(utf16_to_bytes(t, &[(0, 1)]), vec![(0, 2)]);
        assert!(utf16_to_bytes(t, &[(8, 9)]).is_empty());
    }

    #[test]
    fn skips() {
        assert!(skip_word("https://x.org/abc"));
        assert!(skip_word("me@x.org"));
        assert!(skip_word("abc123"));
        assert!(!skip_word("helo"));
        assert_eq!(token("see https://x.org/qq now", 14, 16), "https://x.org/qq");
    }

    #[cfg(windows)]
    #[test]
    fn windows_checker() {
        // the Windows spell checker is present on every Windows 8+ install with English
        let Some(c) = sys::create("en-US") else { return };
        let t = "This sentense has a mispelled word.";
        let r = utf16_to_bytes(t, &c.check(t));
        let words: Vec<&str> = r.iter().map(|&(s, e)| &t[s..e]).collect();
        assert!(words.contains(&"sentense"), "{words:?}");
        assert!(words.contains(&"mispelled"), "{words:?}");
        assert!(c.suggest("sentense").iter().any(|s| s == "sentence"));
    }

    /// Run by `a_checker_thread_ending_leaves_the_time_zone_lookup_working` in a process of its own:
    /// a thread creates a checker (the process's first COM), another thread looks the time zone
    /// up meanwhile, the checker thread ends, the time zone is looked up again.
    #[cfg(windows)]
    #[test]
    #[ignore = "run in its own process by the test below"]
    fn checker_thread_then_time_zone() {
        let (ready_tx, ready) = std::sync::mpsc::channel();
        let (go, go_rx) = std::sync::mpsc::channel::<()>();
        let t = std::thread::spawn(move || {
            let c = sys::create("en-US");
            if let Some(c) = &c { c.check("This sentense"); }
            ready_tx.send(()).unwrap();
            go_rx.recv().unwrap();
        });
        ready.recv().unwrap();
        let first = crate::platform::local_tz();
        go.send(()).unwrap();
        t.join().unwrap();
        assert_eq!(crate::platform::local_tz(), first);
    }

    #[cfg(windows)]
    #[test]
    fn a_checker_thread_ending_leaves_the_time_zone_lookup_working() {
        // regression: the unit tests crashed with STATUS_ACCESS_VIOLATION in about a third of the
        // parallel runs; in a fresh process this order crashed every time
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "rte::spell::tests::checker_thread_then_time_zone", "--ignored", "--test-threads=1"])
            .output().unwrap();
        assert!(out.status.success(), "{:?}\n{}", out.status, String::from_utf8_lossy(&out.stdout));
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
    }
}
