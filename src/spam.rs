//! The spam score, built in (Bulwark has it as its spam-score plugin): reads spam headers, gives a verdict.
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Spam {
    pub verdict: &'static str, // "clean" | "suspicious" | "spam"
    pub score: Option<f64>,
    pub threshold: Option<f64>,
    pub level: usize,
    /// The spam header the verdict came from ("X-Spam-Status", "X-Spamd-Result", …).
    pub header: &'static str,
    report: String,
}

impl Spam {
    pub fn label(&self) -> &'static str {
        match self.verdict { "spam" => "Spam", "suspicious" => "Suspicious", _ => "Clean" }
    }

    pub fn server_header(&self) -> String { format!("{}: {}", self.header, self.report) }
}

pub struct AiReview {
    pub category: String,
    pub text: String,
}

fn get<'a>(h: &'a [Value], name: &str) -> Option<&'a str> {
    h.iter()
        .find(|x| x["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .and_then(|x| x["value"].as_str())
        .map(str::trim)
}

fn num_after(s: &str, key: &str) -> Option<f64> {
    let i = s.find(key)? + key.len();
    let n: String = s[i..].chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
    n.parse().ok().filter(|n: &f64| n.is_finite())
}

fn number(s: &str) -> Option<f64> {
    s.trim().parse().ok().filter(|n: &f64| n.is_finite())
}

fn bracket(s: &str) -> Option<(f64, f64)> {
    let a = s.find('[')?;
    let b = s[a..].find(']')? + a;
    let mut it = s[a + 1..b].split('/');
    Some((number(it.next()?)?, number(it.next()?)?))
}

/// The LLM symbol an `X-Spamd-Result` lists: a symbol name (the identifier before its "(", outside
/// the `[score / threshold]` brackets) with an underscore-delimited LLM token (`LLM_HAM`,
/// `GPT_LLM_SPAM`, not `HALLMARK.COM`), and not one that says the check did not run.
fn llm_symbol(result: &str) -> Option<&str> {
    let mut depth = 0usize;
    let mut start = 0;
    let mut pieces = vec![];
    for (i, c) in result.char_indices() {
        match c {
            '[' => { if depth == 0 { pieces.push(&result[start..i]); } depth += 1; }
            ']' if depth > 0 => { depth -= 1; if depth == 0 { start = i + 1; } }
            _ => {}
        }
    }
    if depth == 0 { pieces.push(&result[start..]); }
    pieces.into_iter().flat_map(|p| p.split([',', ';', ' ', '\t', '\r', '\n']))
        .map(|t| t.split('(').next().unwrap_or("").trim())
        .find(|name| {
            let toks: Vec<String> = name.split('_').map(str::to_ascii_uppercase).collect();
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && toks.iter().any(|t| t == "LLM") && !toks.iter().any(|t| matches!(t.as_str(), "SKIP" | "SKIPPED" | "ERROR" | "DISABLED" | "FAIL" | "FAILED"))
        })
}

fn ai_display(category: String, reason: &str) -> AiReview {
    let reason = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = if reason.is_empty() { category.clone() } else { format!("{category} · {reason}") };
    AiReview { category, text }
}

fn ai_fields(value: &str) -> impl Iterator<Item = &str> {
    let (mut quoted, mut escaped) = (false, false);
    value.split(move |c| {
        if escaped { escaped = false; }
        else if quoted && c == '\\' { escaped = true; }
        else if c == '"' { quoted = !quoted; }
        c == ';' && !quoted
    }).map(str::trim)
}

fn quoted_ai_reason(value: &str) -> String {
    let Some(quoted) = value.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else { return value.to_string() };
    let mut chars = quoted.chars().peekable();
    let mut reason = String::new();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(|next| matches!(*next, '\\' | '"')) {
            reason.push(chars.next().unwrap());
        } else {
            reason.push(c);
        }
    }
    reason
}

/// The AI review is informational. The typed JMAP value is used only for a header present in
/// the trusted ordered block; older cached messages can use the raw value from that block.
pub fn ai_review(h: &[Value], ai_text: Option<&str>) -> Option<AiReview> {
    if let Some(value) = get(h, "X-Spam-LLM") {
        let end = value.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(value.len());
        let category = value[..end].to_uppercase();
        if !matches!(category.as_str(), "LEGITIMATE" | "SPAM" | "SUSPICIOUS") { return None; }
        let mut reason = value[end..].trim();
        if let Some((confidence, rest)) = reason.strip_prefix('(').and_then(|s| s.split_once(')')) {
            if number(confidence).is_some() { reason = rest.trim(); }
        }
        let reason = reason.strip_prefix('(').and_then(|s| s.strip_suffix(')')).unwrap_or(reason);
        return Some(ai_display(category, reason));
    }
    if let Some(raw) = get(h, "X-Spam-AI") {
        let value = ai_text.unwrap_or(raw).replace(['\r', '\n'], "");
        let mut parts = ai_fields(&value);
        let category = parts.next()?;
        static CATEGORY: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"^[\w.:/@+-]+$").unwrap()
        });
        if category.eq_ignore_ascii_case("error") || !CATEGORY.is_match(category) { return None; }
        let category = category.to_uppercase().replace('_', " ");
        let reason = parts.find_map(|p| p.strip_prefix("reason="))
            .map(|s| quoted_ai_reason(s.trim())).unwrap_or_default();
        return Some(ai_display(category, &reason));
    }
    let symbol = get(h, "X-Spamd-Result").and_then(llm_symbol)
        .or_else(|| get(h, "X-Spam-Result").and_then(llm_symbol))?;
    Some(AiReview { category: symbol.to_string(), text: symbol.to_string() })
}

/// Reads the spam headers of `h`. The caller passes only the headers the user's own server wrote
/// ([`crate::auth::server_block`]): a sender can plant any of these further down the message.
pub fn analyze(h: &[Value]) -> Option<Spam> {
    let status = get(h, "X-Spam-Status");
    let br = get(h, "X-Spamd-Result").and_then(bracket);
    // the score, and the header it was read from, in the order they are tried
    let scored: Option<(f64, &'static str)> = status.and_then(|s| num_after(s, "score=")).map(|n| (n, "X-Spam-Status"))
        .or_else(|| get(h, "X-Spam-Score").and_then(|v| number(v).or_else(|| num_after(v, "score="))).map(|n| (n, "X-Spam-Score")))
        .or_else(|| get(h, "X-Rspamd-Score").and_then(number).map(|n| (n, "X-Rspamd-Score")))
        .or(br.map(|b| (b.0, "X-Spamd-Result")));
    let score = scored.map(|s| s.0);
    // Current Stalwart writes a bare Yes/No in X-Spam-Status. Prefer it to the older
    // X-Spam-Score's leading spam/ham word ("spam, score=7.1").
    let word = |v: Option<&str>| v.and_then(|v| {
        let w: String = v.trim_start().chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase();
        match w.as_str() { "spam" | "yes" => Some(true), "ham" | "no" => Some(false), _ => None }
    });
    let status_verdict = word(status);
    let declared = word(get(h, "X-Spam-Score"));
    let required = status.and_then(|s| num_after(s, "required=")).or(br.map(|b| b.1));
    let flag = get(h, "X-Spam-Flag").is_some_and(|f| f.eq_ignore_ascii_case("yes") || f.eq_ignore_ascii_case("true"));
    let action_header = if get(h, "X-Rspamd-Action").is_some() { "X-Rspamd-Action" } else { "X-Spam-Action" };
    let action = get(h, "X-Rspamd-Action").or_else(|| get(h, "X-Spam-Action"));
    let action_spam = action.is_some_and(|a| {
        let a = a.to_lowercase();
        ["reject", "add header", "rewrite subject", "quarantine", "spam"].iter().any(|k| a.contains(k))
    });
    let (verdict, header) = if let Some(spam) = status_verdict {
        // Keep the old near-threshold warning when the status itself supplied both numbers.
        let near_threshold = status.and_then(|s| num_after(s, "score=").zip(num_after(s, "required=")))
            .is_some_and(|(s, r)| s >= 0.6 * r && s < r);
        (if spam { "spam" } else if near_threshold { "suspicious" } else { "clean" }, "X-Spam-Status")
    } else if flag {
        ("spam", "X-Spam-Flag")
    } else if action_spam {
        ("spam", action_header)
    } else if declared == Some(true) {
        ("spam", "X-Spam-Score")
    } else if let Some((s, name)) = scored {
        let verdict = match required {
            Some(r) if s >= r => "spam",
            Some(r) if s >= 0.6 * r => "suspicious",
            _ => "clean",
        };
        (verdict, name)
    } else if declared.is_some() {
        ("clean", "X-Spam-Score")
    } else if action.is_some() {
        ("clean", action_header)
    } else {
        return None;
    };
    let level = get(h, "X-Spam-Level")
        .map(|l| l.matches('*').count().min(15))
        .or(score.map(|s| s.max(0.0).floor().min(15.0) as usize)).unwrap_or(0);
    let raw = get(h, header).unwrap_or_default();
    let report = if header == "X-Spam-Status" {
        // Keep the server's stated verdict, even when the score puts it near the threshold.
        let word = raw.split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or_default();
        if word.eq_ignore_ascii_case("yes") { "Yes" }
        else if word.eq_ignore_ascii_case("no") { "No" }
        else { word }
    } else { raw };
    Some(Spam { verdict, score, threshold: required, level, header, report: report.into() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn status(v: &str) -> [Value; 1] { [json!({"name": "X-Spam-Status", "value": v})] }

    #[test]
    fn a_scored_status_retains_its_threshold_and_near_threshold_warning() {
        let clean = status("No, score=-0.3 required=5.0");
        let spam = analyze(&clean).unwrap();
        assert_eq!((spam.verdict, spam.score, spam.threshold), ("clean", Some(-0.3), Some(5.0)));
        for (s, want) in [("No, score=4 required=5", "suspicious"), ("Yes, score=8 required=5", "spam")] {
            assert_eq!(analyze(&status(s)).unwrap().verdict, want);
        }
        assert!(analyze(&[]).is_none());
    }

    #[test]
    fn new_stalwart_ai_headers_show_only_the_category_and_reason() {
        let review = |value: &str| ai_review(&[json!({"name": "X-Spam-AI", "value": value})], None).map(|r| r.text);
        assert_eq!(review("transactional; p=0.90; confidence=0.88; model=claude-haiku-5-5;\r\n\t tier=1").as_deref(), Some("TRANSACTIONAL"));
        assert_eq!(review("unsolicited_sales; p=0.71; confidence=0.25; model=qwen3-8b; tier=2; uncertain; tier1=legitimate/0.55; shadow; reason=\"cold pitch, no prior contact\"").as_deref(),
            Some("UNSOLICITED SALES · cold pitch, no prior contact"));
        assert_eq!(review("newsletter; reason=\"weekly\r\n\t digest\"").as_deref(), Some("NEWSLETTER · weekly digest"));
        for v in ["error; tier=1; error=\"Request timed out\"", "invalid category; p=0.9", "; tier=1"] {
            assert_eq!(review(v), None, "{v}");
        }
    }

    #[test]
    fn a_legacy_review_shows_just_its_verdict_and_human_reason() {
        let review = |value| ai_review(&[json!({"name": "X-Spam-LLM", "value": value})], None).unwrap().text;
        assert_eq!(review("LEGITIMATE (0.92)"), "LEGITIMATE");
        assert_eq!(review("SUSPICIOUS (lookalike sender domain)"), "SUSPICIOUS · lookalike sender domain");
        assert_eq!(review("SPAM (0.92) (bulk promotion)"), "SPAM · bulk promotion");
    }

    #[test]
    fn a_quoted_ai_reason_can_contain_semicolons_and_escaped_quotes() {
        let value = r#"unsolicited_sales; reason="he wrote \"hi; hello\"; no prior contact"; tier=2"#;
        let headers = [json!({"name": "X-Spam-AI", "value": value})];
        assert_eq!(ai_review(&headers, None).unwrap().text, "UNSOLICITED SALES · he wrote \"hi; hello\"; no prior contact");
    }

    #[test]
    fn the_details_say_which_header_spoke_and_whether_the_ai_did() {
        let s = analyze(&status("No, score=-0.3 required=5.0")).unwrap();
        assert_eq!(s.header, "X-Spam-Status");
        assert!(ai_review(&status("No"), None).is_none());
        // the AI check can report as an LLM symbol in an X-Spamd-Result instead
        let spamd = json!({"name": "X-Spamd-Result", "value": "[1.4 / 15.0] R_SPF_ALLOW(-0.2), LLM_HAM(-1.0)"});
        let s = analyze(&[spamd.clone()]).unwrap();
        assert_eq!(s.header, "X-Spamd-Result");
        assert_eq!(ai_review(&[spamd.clone()], None).unwrap().text, "LLM_HAM");
        // with a score of its own the Rspamd header is the one that reported
        assert_eq!(analyze(&[spamd, json!({"name": "X-Rspamd-Score", "value": "1.4"})]).unwrap().header, "X-Rspamd-Score");
        let s = analyze(&status("Yes, score=8 required=5")).unwrap();
        assert_eq!(s.verdict, "spam");
    }

    #[test]
    fn an_llm_is_a_symbol_name_with_an_llm_token_and_a_verdict_that_parses() {
        let spamd = |v: &str| [json!({"name": "X-Spamd-Result", "value": v})];
        // a word that merely contains the letters is not the review
        assert!(ai_review(&spamd("[1.0 / 15.0] HALLMARK.COM(0.1), FROM_LLMS_R_US(0.1) MIME_GOOD(-0.1)"), None).is_none());
        // nor is a symbol inside the brackets, a skipped or errored check, or an options text
        assert!(ai_review(&spamd("[1.0 / 15.0] LLM_SKIPPED(0), LLM_ERROR(0), X(1.0)[LLM_HAM]"), None).is_none());
        assert_eq!(ai_review(&spamd("[1.0 / 15.0] GPT_LLM_SPAM(2.0)"), None).unwrap().text, "GPT_LLM_SPAM");
        // a skipped, empty or errored X-Spam-LLM is no review
        for v in ["skipped", "", "error: timeout", "disabled"] {
            let headers = [json!({"name": "X-Spam-LLM", "value": v}), json!({"name": "X-Spam-AI", "value": "spam"})];
            assert!(ai_review(&headers, Some("spam")).is_none(), "{v:?}");
        }
        assert_eq!(analyze(&[json!({"name": "X-Spam-LLM", "value": "skipped"})]).map(|s| s.verdict), None);
    }

    #[test]
    fn legacy_ai_wins_and_neither_ai_header_changes_the_spam_verdict() {
        let ai = json!({"name": "X-Spam-AI", "value": "spam; tier=1"});
        let legacy = json!({"name": "X-Spam-LLM", "value": "SUSPICIOUS (lookalike sender domain)"});
        assert_eq!(ai_review(&[ai.clone(), legacy.clone()], Some("spam; tier=1")).unwrap().text,
            "SUSPICIOUS · lookalike sender domain");
        assert!(analyze(&[ai.clone(), legacy.clone()]).is_none());
        let [status] = status("No, score=1.3 required=5.0");
        let baseline = analyze(&[status.clone()]);
        assert_eq!(analyze(&[status.clone(), ai]), baseline);
        assert_eq!(analyze(&[status, legacy]), baseline);
        assert!(ai_review(&[], Some("spam; tier=1")).is_none(), "a typed value alone has no provenance");
    }

    #[test]
    fn scores_are_finite_stars_are_capped_and_the_header_is_the_one_that_decided() {
        let one = |n: &str, v: &str| [json!({"name": n, "value": v})];
        for v in ["inf", "NaN", "-inf"] {
            assert!(analyze(&one("X-Spam-Score", v)).is_none(), "{v}");
        }
        let level = "*".repeat(500);
        let s = analyze(&[json!({"name": "X-Spam-Score", "value": "3"}), json!({"name": "X-Spam-Level", "value": level})]).unwrap();
        assert_eq!(s.level, 15);
        assert_eq!(analyze(&one("X-Rspamd-Action", "reject")).unwrap().header, "X-Rspamd-Action");
        assert_eq!(analyze(&one("X-Spam-Action", "add header")).unwrap().header, "X-Spam-Action");
        let s = analyze(&[json!({"name": "X-Spam-Score", "value": "1"}), json!({"name": "X-Spam-Flag", "value": "YES"})]).unwrap();
        assert_eq!(s.header, "X-Spam-Flag");
    }

    #[test]
    fn current_stalwart_formats_are_read() {
        let hd = |v: &[(&str, &str)]| v.iter().map(|(n, x)| json!({"name": n, "value": x})).collect::<Vec<_>>();
        // ingest writes a bare verdict, the score and symbols come in their own headers
        let s = analyze(&hd(&[("X-Spam-Status", "No"), ("X-Spam-Score", "ham, score=1.23"), ("X-Spam-Result", "TAG (1.00), OTHER_TAG (-0.50)")])).unwrap();
        assert_eq!((s.verdict, s.score, s.header), ("clean", Some(1.23), "X-Spam-Status"));
        let s = analyze(&hd(&[("X-Spam-Status", "Yes"), ("X-Spam-Score", "1.3")])).unwrap();
        assert_eq!((s.verdict, s.score, s.header), ("spam", Some(1.3), "X-Spam-Status"));
        let s = analyze(&hd(&[("X-Spam-Score", "spam, score=9"), ("X-Spam-Status", "No"), ("X-Spam-Flag", "YES")])).unwrap();
        assert_eq!((s.verdict, s.header), ("clean", "X-Spam-Status"));
        let s = analyze(&hd(&[("X-Spam-Score", "spam, score=7.1, avg_confidence=0.9")])).unwrap();
        assert_eq!((s.verdict, s.score), ("spam", Some(7.1)));
        // a bare Yes is spam, "No, reason=..." is clean and carries no score
        let s = analyze(&status("Yes")).unwrap();
        assert_eq!((s.verdict, s.score, s.header), ("spam", None, "X-Spam-Status"));
        let s = analyze(&status("No, reason=trusted sender")).unwrap();
        assert_eq!((s.verdict, s.score), ("clean", None));
        // the LLM symbol in X-Spam-Result
        let headers = hd(&[("X-Spam-Score", "ham, score=1"), ("X-Spam-Result", "TAG (1.00), LLM_HAM (-0.50)")]);
        assert_eq!(ai_review(&headers, None).unwrap().text, "LLM_HAM");
        // first match wins: a later score header does not override the first
        let s = analyze(&hd(&[("X-Spam-Score", "ham, score=1"), ("X-Spam-Score", "spam, score=9")])).unwrap();
        assert_eq!((s.verdict, s.score), ("clean", Some(1.0)));
        // the older forms still read
        assert_eq!(analyze(&status("Yes, score=7.5 required=5.0")).unwrap().score, Some(7.5));
    }
}
