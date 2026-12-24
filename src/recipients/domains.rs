//! Advisory only. Never consult the network or change an address at send time.
use std::collections::HashSet;

const PROVIDERS: &[&str] = &[
    "gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com",
    "yahoo.com", "icloud.com", "me.com", "proton.me", "protonmail.com",
    "gmx.de", "gmx.net", "web.de", "yandex.com", "yandex.ru", "mail.ru", "aol.com",
];

// Real providers and regional addresses that are never typo candidates.
const NO_HINT: &[&str] = &[
    "ymail.com", "rocketmail.com", "mail.com", "email.com", "gmx.at", "gmx.ch",
    "mail.ua", "yandex.ua", "yandex.by", "yandex.kz", "live.ca", "live.cn", "live.no",
];

/// Restricted Damerau-Levenshtein distance: typing adjacent letters out of order
/// is one slip. Inputs are short ASCII domains.
fn distance(input: &[u8], target: &[u8]) -> usize {
    let mut prev = [0; 16];
    let mut row = std::array::from_fn::<_, 16, _>(|i| i);
    for (i, &a) in input.iter().enumerate() {
        let mut next = [0; 16];
        next[0] = i + 1;
        for (j, &b) in target.iter().enumerate() {
            let mut d = (row[j] + usize::from(a != b)).min(row[j + 1].min(next[j]) + 1);
            if i > 0 && j > 0 && input[i - 1] == b && target[j - 1] == a {
                d = d.min(prev[j - 1] + 1);
            }
            next[j + 1] = d;
        }
        prev = row;
        row = next;
    }
    row[target.len()]
}

pub(crate) fn suggest_domain(input: &str, known: &HashSet<String>) -> Option<&'static str> {
    if input.len() > 16 || !input.is_ascii() { return None; }
    let domain = input.to_ascii_lowercase();
    let (host, suffix) = domain.split_once('.')?;
    if suffix.contains('.') || host.is_empty() || suffix.is_empty()
        || known.contains(&domain) || NO_HINT.contains(&domain.as_str()) { return None; }
    // A familiar name may have its own regional service. The one requested
    // exception is a dropped final m in gmail.com.
    if domain == "gmail.co" { return Some("gmail.com"); }
    if PROVIDERS.iter().any(|p| p.split_once('.').is_some_and(|(name, _)| host == name)) { return None; }
    let mut best = None;
    let mut limit = 3;
    for &candidate in PROVIDERS {
        if domain.len().abs_diff(candidate.len()) > 2 { continue; }
        let (provider, ending) = candidate.split_once('.')?;
        // A short country domain can easily be a different real provider.
        if host.len() <= 3 && suffix.len() == 2 && suffix != ending { continue; }
        if host.len() <= 2 && host != provider { continue; }
        let d = distance(domain.as_bytes(), candidate.as_bytes());
        if d >= 2 && host.len() <= 3 { continue; }
        if d < limit { limit = d; best = Some(candidate); }
        else if d == limit { best = None; }
    }
    best
}

#[test]
fn review_real_mail_providers_are_never_corrected() {
    let known = HashSet::new();
    for domain in ["ymail.com", "rocketmail.com", "mail.com", "email.com", "gmx.at", "gmx.ch",
        "mail.ua", "yandex.ua", "yandex.by", "yandex.kz", "live.ca", "live.cn", "live.no",
        "protonmail.ch", "yahoo.ca", "YAHOO.CO", "hotmail.ca", "gmail.de", "yandex.fr"] {
        assert!(suggest_domain(domain, &known).is_none());
    }
    for (input, expected) in [("gmial.com", "gmail.com"), ("gmail.co", "gmail.com"),
        ("hotnail.com", "hotmail.com"), ("outllok.con", "outlook.com")] {
        assert_eq!(suggest_domain(input, &known), Some(expected));
    }
}

#[test]
fn likely_domain_slips_skip_known_and_short_domains() {
    let known = std::collections::HashSet::from(["gnail.com".to_string()]);
    for (input, expected) in [("gmial.com", "gmail.com"), ("gmail.co", "gmail.com"),
        ("hotnail.com", "hotmail.com"), ("outllok.con", "outlook.com")] {
        assert_eq!(suggest_domain(input, &known), Some(expected));
    }
    for domain in ["gmail.com", "gnail.com", "gmx.at", "me.uk", "x.io", "example.org"] {
        assert!(suggest_domain(domain, &known).is_none());
    }
}
