//! The spam score, built in (Bulwark has it as its spam-score plugin): reads spam headers, gives a verdict.
use serde_json::Value;

pub struct Spam {
    pub verdict: &'static str, // "clean" | "suspicious" | "spam"
    pub detail: String,
    pub score: Option<f64>,
    /// The spam header the verdict came from ("X-Spam-Status", "X-Spamd-Result", …).
    pub header: &'static str,
    /// Stalwart's LLM (AI) spam review of the message: the raw `X-Spam-LLM` value, or the LLM
    /// symbol an `X-Spamd-Result` lists. None: nothing identifies a review.
    pub llm: Option<String>,
}

/// The header chip's label — "Clean · -0.30", "Suspicious · 4.20", "Spam · 8.00" — with its
/// verdict; None: the message carries no score.
pub fn chip(headers: &[Value]) -> Option<(String, &'static str)> {
    let s = analyze(headers)?;
    let score = s.score.filter(|s| s.is_finite())?;
    let name = match s.verdict { "clean" => "Clean", "spam" => "Spam", _ => "Suspicious" };
    Some((format!("{name} · {score:.2}"), s.verdict))
}

/// Without the clean toggle the reader still shows suspicious and spam verdicts.
pub fn visible(headers: &[Value], show_clean: bool) -> Option<Spam> {
    analyze(headers).filter(|s| show_clean || s.verdict != "clean")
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
    // a stated verdict: X-Spam-Score's leading spam/ham word ("spam, score=7.1"), a bare Yes/No in
    // X-Spam-Status (current Stalwart writes no score there); the first header that states one decides
    let word = |v: Option<&str>| v.and_then(|v| {
        let w: String = v.trim_start().chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase();
        match w.as_str() { "spam" | "yes" => Some(true), "ham" | "no" => Some(false), _ => None }
    });
    let declared: Option<(bool, &'static str)> = word(get(h, "X-Spam-Score")).map(|b| (b, "X-Spam-Score"))
        .or_else(|| word(status).map(|b| (b, "X-Spam-Status")));
    let declared_spam = declared.is_some_and(|d| d.0);
    let required = status.and_then(|s| num_after(s, "required=")).or(br.map(|b| b.1));
    let flag = get(h, "X-Spam-Flag").is_some_and(|f| f.eq_ignore_ascii_case("yes") || f.eq_ignore_ascii_case("true"));
    let action_header = if get(h, "X-Rspamd-Action").is_some() { "X-Rspamd-Action" } else { "X-Spam-Action" };
    let action = get(h, "X-Rspamd-Action").or_else(|| get(h, "X-Spam-Action"));
    let action_spam = action.is_some_and(|a| {
        let a = a.to_lowercase();
        ["reject", "add header", "rewrite subject", "quarantine", "spam"].iter().any(|k| a.contains(k))
    });
    // Stalwart's AI verdict: only a value that parses as one counts (a skipped, empty or errored
    // review says nothing); the raw text rides along for display
    let llm = get(h, "X-Spam-LLM").and_then(|v| {
        let up = v.to_uppercase();
        ["LEGITIMATE", "SPAM", "SUSPICIOUS"].into_iter().find(|k| up.starts_with(k)).map(|k| (k, v))
    });
    // ... or an LLM symbol in an X-Spamd-Result
    let llm_evidence = llm.map(|l| l.1).or_else(|| get(h, "X-Spamd-Result").and_then(llm_symbol))
        .or_else(|| get(h, "X-Spam-Result").and_then(llm_symbol));
    if score.is_none() && !flag && action.is_none() && llm.is_none() && declared.is_none() {
        return None;
    }
    let mut verdict = if flag || action_spam || declared_spam {
        "spam"
    } else {
        match (score, required) {
            (Some(s), Some(r)) if s >= r => "spam",
            (Some(s), Some(r)) if s >= 0.6 * r => "suspicious",
            _ => "clean",
        }
    };
    if verdict == "clean" {
        match llm.map(|l| l.0) {
            Some("SPAM") => verdict = "spam",
            Some("SUSPICIOUS") => verdict = "suspicious",
            _ => {}
        }
    }
    // the header the verdict came from: the flag or the action when one made it spam, else the score's
    let header = if flag { "X-Spam-Flag" }
        else if action_spam { action_header }
        else if declared_spam { declared.map_or("X-Spam-Status", |d| d.1) }
        else if let Some((_, name)) = scored { name }
        else if let Some((_, name)) = declared { name }
        else if action.is_some() { action_header }
        else { "X-Spam-LLM" };
    let mut parts = vec![];
    match (score, required) {
        (Some(s), Some(r)) => parts.push(format!("Score {s:.2} / {r:.2} threshold")),
        (Some(s), None) => parts.push(format!("Score {s:.2}")),
        _ => {}
    }
    let stars = get(h, "X-Spam-Level")
        .map(|l| l.matches('*').count().min(15))
        .or(score.map(|s| s.max(0.0).floor().min(15.0) as usize));
    if let Some(n) = stars {
        if n > 0 {
            parts.push("\u{2605}".repeat(n));
        }
    }
    if let Some(a) = action {
        parts.push(format!("Action: {a}"));
    }
    if let Some((_, raw)) = llm {
        parts.push(format!("AI: {raw}"));
    }
    Some(Spam { verdict, detail: parts.join("  \u{00B7}  "), score, header, llm: llm_evidence.map(String::from) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn status(v: &str) -> [Value; 1] { [json!({"name": "X-Spam-Status", "value": v})] }

    #[test]
    fn the_display_switch_only_hides_clean_scores() {
        let clean = status("No, score=-0.3 required=5.0");
        assert!(visible(&clean, false).is_none());
        assert_eq!(visible(&clean, true).unwrap().detail, "Score -0.30 / 5.00 threshold");
        for (s, want) in [("No, score=4 required=5", "suspicious"), ("Yes, score=8 required=5", "spam")] {
            assert_eq!(visible(&status(s), false).unwrap().verdict, want);
        }
        assert!(visible(&[], true).is_none());
    }

    #[test]
    fn the_chip_names_the_verdict_and_its_score_and_needs_a_score() {
        assert_eq!(chip(&status("No, score=-0.3 required=5.0")), Some(("Clean · -0.30".into(), "clean")));
        assert_eq!(chip(&status("No, score=4 required=5")), Some(("Suspicious · 4.00".into(), "suspicious")));
        assert_eq!(chip(&status("Yes, score=8 required=5")), Some(("Spam · 8.00".into(), "spam")));
        // a verdict without a number (a flag, or the LLM alone) has no chip to show
        assert_eq!(chip(&[json!({"name": "X-Spam-Flag", "value": "YES"})]), None);
        assert_eq!(chip(&[json!({"name": "X-Spam-LLM", "value": "SPAM (0.9)"})]), None);
        assert_eq!(chip(&[]), None);
    }

    #[test]
    fn the_details_say_which_header_spoke_and_whether_the_ai_did() {
        let s = analyze(&status("No, score=-0.3 required=5.0")).unwrap();
        assert_eq!(s.header, "X-Spam-Status");
        assert_eq!(s.llm, None);
        let s = analyze(&[json!({"name": "X-Spam-Score", "value": "1.5"}), json!({"name": "X-Spam-LLM", "value": "LEGITIMATE (0.92)"})]).unwrap();
        assert_eq!(s.header, "X-Spam-Score");
        assert_eq!(s.llm.as_deref(), Some("LEGITIMATE (0.92)"));
        // the AI check can report as an LLM symbol in an X-Spamd-Result instead
        let spamd = json!({"name": "X-Spamd-Result", "value": "[1.4 / 15.0] R_SPF_ALLOW(-0.2), LLM_HAM(-1.0)"});
        let s = analyze(&[spamd.clone()]).unwrap();
        assert_eq!(s.header, "X-Spamd-Result");
        assert_eq!(s.llm.as_deref(), Some("LLM_HAM"));
        // with a score of its own the Rspamd header is the one that reported
        assert_eq!(analyze(&[spamd, json!({"name": "X-Rspamd-Score", "value": "1.4"})]).unwrap().header, "X-Rspamd-Score");
        let s = analyze(&status("Yes, score=8 required=5")).unwrap();
        assert_eq!(s.verdict, "spam");
        assert_eq!(s.llm, None);
    }

    #[test]
    fn an_llm_is_a_symbol_name_with_an_llm_token_and_a_verdict_that_parses() {
        let spamd = |v: &str| [json!({"name": "X-Spamd-Result", "value": v})];
        // a word that merely contains the letters is not the review
        assert_eq!(analyze(&spamd("[1.0 / 15.0] HALLMARK.COM(0.1), FROM_LLMS_R_US(0.1) MIME_GOOD(-0.1)")).unwrap().llm, None);
        // nor is a symbol inside the brackets, a skipped or errored check, or an options text
        assert_eq!(analyze(&spamd("[1.0 / 15.0] LLM_SKIPPED(0), LLM_ERROR(0), X(1.0)[LLM_HAM]")).unwrap().llm, None);
        assert_eq!(analyze(&spamd("[1.0 / 15.0] GPT_LLM_SPAM(2.0)")).unwrap().llm.as_deref(), Some("GPT_LLM_SPAM"));
        // a skipped, empty or errored X-Spam-LLM is no review
        for v in ["skipped", "", "error: timeout", "disabled"] {
            let s = analyze(&[json!({"name": "X-Spam-LLM", "value": v}), json!({"name": "X-Spam-Score", "value": "1"})]).unwrap();
            assert_eq!(s.llm, None, "{v:?}");
        }
        assert_eq!(analyze(&[json!({"name": "X-Spam-LLM", "value": "skipped"})]).map(|s| s.verdict), None);
    }

    #[test]
    fn scores_are_finite_stars_are_capped_and_the_header_is_the_one_that_decided() {
        let one = |n: &str, v: &str| [json!({"name": n, "value": v})];
        for v in ["inf", "NaN", "-inf"] {
            assert!(analyze(&one("X-Spam-Score", v)).is_none(), "{v}");
        }
        let level = "*".repeat(500);
        let s = analyze(&[json!({"name": "X-Spam-Score", "value": "3"}), json!({"name": "X-Spam-Level", "value": level})]).unwrap();
        assert_eq!(s.detail.matches('\u{2605}').count(), 15);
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
        assert_eq!((s.verdict, s.score, s.header), ("clean", Some(1.23), "X-Spam-Score"));
        assert_eq!(chip(&hd(&[("X-Spam-Score", "ham, score=1.23")])), Some(("Clean · 1.23".into(), "clean")));
        let s = analyze(&hd(&[("X-Spam-Score", "spam, score=7.1, avg_confidence=0.9")])).unwrap();
        assert_eq!((s.verdict, s.score), ("spam", Some(7.1)));
        // a bare Yes is spam, "No, reason=..." is clean and carries no score
        let s = analyze(&status("Yes")).unwrap();
        assert_eq!((s.verdict, s.score, s.header), ("spam", None, "X-Spam-Status"));
        let s = analyze(&status("No, reason=trusted sender")).unwrap();
        assert_eq!((s.verdict, s.score), ("clean", None));
        // the LLM symbol in X-Spam-Result
        let s = analyze(&hd(&[("X-Spam-Score", "ham, score=1"), ("X-Spam-Result", "TAG (1.00), LLM_HAM (-0.50)")])).unwrap();
        assert_eq!(s.llm.as_deref(), Some("LLM_HAM"));
        // first match wins: a later score header does not override the first
        let s = analyze(&hd(&[("X-Spam-Score", "ham, score=1"), ("X-Spam-Score", "spam, score=9")])).unwrap();
        assert_eq!((s.verdict, s.score), ("clean", Some(1.0)));
        // the older forms still read
        assert_eq!(analyze(&status("Yes, score=7.5 required=5.0")).unwrap().score, Some(7.5));
    }
}
