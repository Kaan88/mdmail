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
    n.parse().ok()
}

fn bracket(s: &str) -> Option<(f64, f64)> {
    let a = s.find('[')?;
    let b = s[a..].find(']')? + a;
    let mut it = s[a + 1..b].split('/');
    Some((it.next()?.trim().parse().ok()?, it.next()?.trim().parse().ok()?))
}

pub fn analyze(h: &[Value]) -> Option<Spam> {
    let status = get(h, "X-Spam-Status");
    let br = get(h, "X-Spamd-Result").and_then(bracket);
    let score = status
        .and_then(|s| num_after(s, "score="))
        .or_else(|| get(h, "X-Spam-Score").and_then(|s| s.parse().ok()))
        .or_else(|| get(h, "X-Rspamd-Score").and_then(|s| s.parse().ok()))
        .or(br.map(|b| b.0));
    let required = status.and_then(|s| num_after(s, "required=")).or(br.map(|b| b.1));
    let flag = get(h, "X-Spam-Flag").is_some_and(|f| f.eq_ignore_ascii_case("yes") || f.eq_ignore_ascii_case("true"));
    let action = get(h, "X-Rspamd-Action").or_else(|| get(h, "X-Spam-Action"));
    let action_spam = action.is_some_and(|a| {
        let a = a.to_lowercase();
        ["reject", "add header", "rewrite subject", "quarantine", "spam"].iter().any(|k| a.contains(k))
    });
    let llm_value = get(h, "X-Spam-LLM");
    let llm = llm_value.and_then(|v| {
        let up = v.to_uppercase();
        ["LEGITIMATE", "SPAM", "SUSPICIOUS"].into_iter().find(|k| up.starts_with(k)).map(|k| (k, v))
    });
    // Stalwart's AI check can also report as an LLM symbol in an X-Spamd-Result
    let llm_evidence = llm_value.or_else(|| get(h, "X-Spamd-Result")
        .and_then(|r| r.split(|c: char| ",; ()[]".contains(c)).find(|s| s.contains("LLM"))));
    // the header the verdict came from, in the order the score is read
    let header = if get(h, "X-Spam-Status").is_some() { "X-Spam-Status" }
        else if get(h, "X-Spamd-Result").is_some() { "X-Spamd-Result" }
        else if get(h, "X-Rspamd-Score").is_some() { "X-Rspamd-Score" }
        else if get(h, "X-Spam-Score").is_some() { "X-Spam-Score" }
        else if flag { "X-Spam-Flag" }
        else { "X-Spam-LLM" };
    if score.is_none() && !flag && action.is_none() && llm.is_none() {
        return None;
    }
    let mut verdict = if flag || action_spam {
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
    let mut parts = vec![];
    match (score, required) {
        (Some(s), Some(r)) => parts.push(format!("Score {s:.2} / {r:.2} threshold")),
        (Some(s), None) => parts.push(format!("Score {s:.2}")),
        _ => {}
    }
    let stars = get(h, "X-Spam-Level")
        .map(|l| l.matches('*').count())
        .or(score.map(|s| s.max(0.0).floor().min(15.0) as usize));
    if let Some(n) = stars {
        if n > 0 {
            parts.push("★".repeat(n));
        }
    }
    if let Some(a) = action {
        parts.push(format!("Action: {a}"));
    }
    if let Some((_, raw)) = llm {
        parts.push(format!("AI: {raw}"));
    }
    Some(Spam { verdict, detail: parts.join("  ·  "), score, header, llm: llm_evidence.map(String::from) })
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
        let s = analyze(&[json!({"name": "X-Spamd-Result", "value": "[1.4 / 15.0] R_SPF_ALLOW(-0.2), LLM_HAM(-1.0)"}), json!({"name": "X-Rspamd-Score", "value": "1.4"})]).unwrap();
        assert_eq!(s.header, "X-Spamd-Result");
        assert_eq!(s.llm.as_deref(), Some("LLM_HAM"));
        let s = analyze(&status("Yes, score=8 required=5")).unwrap();
        assert_eq!(s.verdict, "spam");
        assert_eq!(s.llm, None);
    }
}
