//! What happens when the saved sign-in cannot be used at start-up: told apart (the server turned
//! it down, or it could not be asked), retried when it is only the network, always said out loud,
//! and never dropped from the store. Pure functions; `restore_session` in main.rs uses them.
use crate::jmap::{auth_rejected, normalize_base};
use serde_json::Value;
use std::time::Duration;

fn domain_name(domain: &str) -> bool {
    domain.split('.').all(|label| {
        !label.is_empty() && !label.starts_with('-') && !label.ends_with('-')
            && label.chars().all(|c| c.is_alphanumeric() || c == '-')
    })
}

pub fn address_domain(address: &str) -> Option<&str> {
    let (name, domain) = address.split_once('@')?;
    let address_ok = !name.is_empty() && !name.starts_with('.') && !name.ends_with('.') && !name.contains("..")
        && !name.contains(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '(' | ')' | '[' | ']' | ',' | ';' | ':' | '"' | '\\'));
    (address_ok && domain.contains('.') && domain_name(domain)).then_some(domain)
}

/// Validate an explicit server before discovery, connection or persistence.
pub fn check_server(server: &str) -> Result<(), String> {
    const INVALID: &str = "Enter a valid mail server address.";
    const INSECURE: &str = "Sign in over https: an address starting with http:// is only allowed for localhost.";
    let s = server.trim().to_ascii_lowercase();
    let rest = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(&s);
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.ends_with(':') || authority.contains('@')
        || rest.contains("://") || rest.contains("http:") || rest.contains("https:")
        || rest.contains(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '?' | '#')) {
        return Err(INVALID.into());
    }
    let url = reqwest::Url::parse(&normalize_base(server)).map_err(|_| INVALID.to_string())?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(INVALID.into());
    }
    if !crate::jmap::secure_or_loopback(&url) { return Err(INSECURE.into()); }
    let host = url.host_str().unwrap_or("");
    if host != "localhost" && host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_err()
        && !domain_name(host.trim_end_matches('.')) { return Err(INVALID.into()); }
    Ok(())
}

pub fn valid_username(user: &str) -> bool {
    !user.trim().is_empty() && !user.chars().any(char::is_control)
}

pub fn check_login(server: &str, user: &str) -> Result<(), String> {
    if !valid_username(user) { return Err("Enter your email address or username.".into()); }
    check_server(server)
}

pub fn can_restore(v: &Value) -> bool {
    if v["signAgain"] == true { return false; }
    let user = v["user"].as_str().unwrap_or("");
    let server = v["server"].as_str().unwrap_or("");
    if check_server(server).is_err() { return false; }
    let nonempty = |k: &str| v[k].as_str().is_some_and(|s| !s.is_empty());
    match v["kind"].as_str() {
        Some("password") => valid_username(v["authUser"].as_str().unwrap_or(user)) && nonempty("pass"),
        Some("oauth") => nonempty("refresh") && nonempty("client") && v["endpoint"].as_str()
            .and_then(|s| reqwest::Url::parse(s).ok()).is_some_and(|u| crate::jmap::secure_or_loopback(&u)),
        _ => false,
    }
}

/// One attempt to open a remembered session. The caller owns retry and session lifetime.
pub fn connect(v: &Value) -> Result<crate::jmap::Client, String> {
    let server = v["server"].as_str().unwrap_or("");
    let user = v["user"].as_str().unwrap_or("");
    if v["kind"] == "oauth" {
        let t = crate::oauth::Tokens {
            access: String::new(),
            refresh: v["refresh"].as_str().map(String::from),
            expires: None,
            token_endpoint: v["endpoint"].as_str().unwrap_or("").into(),
            client_id: v["client"].as_str().unwrap_or("").into(),
            client_secret: crate::oauth::saved_client_secret(v, "clientSecret"),
            password_code: v["passwordCode"] == true,
            scope: v["scope"].as_str().unwrap_or("").into(),
            scopes_offered: v["scopesOffered"].as_bool().unwrap_or(false),
            scopes_requested: v["scopesRequested"].as_str().map(String::from),
            user: v["loginId"].as_str().unwrap_or("").to_owned(),
        };
        crate::jmap::Client::connect_oauth(server, t)
    } else if let Some(e) = crate::jmap::cleared_password_rejection(&v) {
        // a password that was cleared (it cannot sign in on its own): nothing to try
        Err(e)
    } else {
        let mut client = crate::jmap::Client::connect(server, v["authUser"].as_str().unwrap_or(user), v["pass"].as_str().unwrap_or(""))?;
        client.app_password = v["appPassword"] == true;
        Ok(client)
    }
}

/// Seconds to wait before retry 1, 2, 3 and 4 of a restore at start-up that failed for a
/// reason other than the server turning the sign-in down.
const RETRY_SECONDS: [u64; 4] = [2, 5, 15, 30];

pub fn retry_delay(attempt: usize) -> Option<Duration> {
    RETRY_SECONDS.get(attempt).copied().map(Duration::from_secs)
}

#[derive(Debug, PartialEq)]
pub enum RestoreOutcome {
    /// Not the server's verdict (no network yet, a timeout, a 5xx): wait, then try again.
    Retry(Duration),
    /// Show the login form with this text; the stored sign-in stays where it is.
    ShowForm(String),
}

/// The host of a server address as typed or normalized (no scheme, port or path).
pub fn server_host(server: &str) -> String {
    server.trim().trim_start_matches("https://").trim_start_matches("http://").split(['/', ':']).next().unwrap_or("").to_string()
}

/// Who a saved sign-in is for in a message: the user, or the server's host when the user is
/// blank (a 0.1.0 SSO session has no user); never an empty name.
pub fn who(user: &str, server: &str) -> String {
    let user = user.trim();
    if !user.is_empty() { return user.to_string(); }
    let host = server_host(server);
    if host.is_empty() { "This account".to_string() } else { host }
}

/// The text for a saved sign-in the server turned down. A cleared saved password was never sent,
/// so its own text says what happened instead.
pub fn turned_down(who: &str, err: &str) -> String {
    if err == crate::jmap::CLEARED_PASSWORD { return format!("{who}: {err}"); }
    format!("{who}: the saved sign-in was turned down by the server (expired or revoked). Sign in again. The server said: {err} Your saved sign-in stays on this computer until you sign in.")
}

/// What to do about a failed restore at start-up: `attempt` counts the tries made so far
/// (0 after the first failure).
pub fn restore_outcome(err: &str, attempt: usize, user: &str, server: &str) -> RestoreOutcome {
    if auth_rejected(err) { return RestoreOutcome::ShowForm(turned_down(&who(user, server), err)); }
    match retry_delay(attempt) {
        Some(delay) => RestoreOutcome::Retry(delay),
        None => {
            let host = server_host(server);
            let host = if host.is_empty() { "the server".to_string() } else { host };
            RestoreOutcome::ShowForm(format!("Could not reach {host} to restore your sign-in: {err} Your saved sign-in is kept; try again, or sign in."))
        }
    }
}

/// The one diagnostic line of a start, without a single value (no token, password, user or
/// server name): where the entry came from, its kind, whether its user was blank, how it went.
pub fn line(source: &str, kind: &str, user_empty: bool, outcome: &str) -> String {
    format!("restore: source={source} kind={kind} user_empty={user_empty} outcome={outcome}")
}

/// Write the line to stderr and to `restore.log` in the config folder (the last 20 starts).
pub fn log(line: &str) {
    eprintln!("{line}");
    let path = crate::config_dir().join("restore.log");
    let mut lines: Vec<String> = std::fs::read_to_string(&path).map(|s| s.lines().map(String::from).collect()).unwrap_or_default();
    lines.push(line.to_string());
    let from = lines.len().saturating_sub(20);
    let _ = std::fs::create_dir_all(crate::config_dir());
    let _ = std::fs::write(&path, lines[from..].join("\n") + "\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRANT: &str = "Session expired; sign in again. (Token request failed (400 Bad Request): invalid_grant )";

    #[test]
    fn a_rejection_is_final_and_says_so_with_a_name() {
        let RestoreOutcome::ShowForm(m) = restore_outcome(GRANT, 0, "ann@example.test", "https://mail.example.test") else { panic!("rejection must end the attempt") };
        assert!(m.starts_with("ann@example.test: the saved sign-in was turned down by the server"), "{m}");
        assert!(m.contains("invalid_grant") && m.contains("until you sign in"));
        // a blank user (a 0.1.0 SSO session) is named by the server, never by an empty string
        let RestoreOutcome::ShowForm(m) = restore_outcome(GRANT, 3, "", "https://mail.example.test:8443/x") else { panic!() };
        assert!(m.starts_with("mail.example.test: the saved"), "{m}");
        let RestoreOutcome::ShowForm(m) = restore_outcome(GRANT, 0, "  ", "") else { panic!() };
        assert!(m.starts_with("This account: the saved"), "{m}");
        assert!(!m.starts_with(':') && !m.starts_with(' '));
        // the same for a token the JMAP server turned down and for a wrong password
        for e in ["The server did not accept the sign-in token.", "Wrong username or password", crate::jmap::MFA_REQUIRED] {
            assert!(matches!(restore_outcome(e, 0, "ann@example.test", "x"), RestoreOutcome::ShowForm(_)));
        }
    }

    #[test]
    fn a_cleared_saved_password_is_not_called_turned_down_by_the_server() {
        let RestoreOutcome::ShowForm(m) = restore_outcome(crate::jmap::CLEARED_PASSWORD, 0, "ann@example.test", "x") else { panic!("final") };
        assert_eq!(m, format!("ann@example.test: {}", crate::jmap::CLEARED_PASSWORD));
        assert!(!m.contains("turned down by the server"), "{m}");
    }

    #[test]
    fn trouble_with_the_network_retries_with_backoff_and_then_says_why() {
        for e in ["error sending request: timed out", "Token request failed (503 Service Unavailable):  ", "Server returned 502", "error sending request for url"] {
            for (attempt, secs) in [2u64, 5, 15, 30].into_iter().enumerate() {
                assert_eq!(restore_outcome(e, attempt, "ann@example.test", "https://mail.example.test"), RestoreOutcome::Retry(Duration::from_secs(secs)), "{e} attempt {attempt}");
            }
            let RestoreOutcome::ShowForm(m) = restore_outcome(e, 4, "ann@example.test", "https://mail.example.test") else { panic!("{e}") };
            assert!(m.starts_with("Could not reach mail.example.test to restore your sign-in:") && m.contains(e), "{m}");
            assert!(!m.contains("turned down"));
        }
    }

    #[test]
    fn the_host_and_the_name_in_messages() {
        assert_eq!(server_host("https://mail.example.test/"), "mail.example.test");
        assert_eq!(server_host("mail.example.test:8080"), "mail.example.test");
        assert_eq!(who("ann@example.test", "https://mail.example.test"), "ann@example.test");
        assert_eq!(who("", "mail.example.test"), "mail.example.test");
    }

    #[test]
    fn the_diagnostic_line_carries_no_value() {
        let l = line("legacy", "oauth", true, "rejected");
        assert_eq!(l, "restore: source=legacy kind=oauth user_empty=true outcome=rejected");
    }
}
