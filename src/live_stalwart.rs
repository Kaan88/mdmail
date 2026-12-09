//! Loopback endpoint for ignored Stalwart tests. MDMAIL_TEST_STALWART_PORT overrides
//! the regular and settings fixture defaults.
use crate::jmap::Client;
use serde_json::Value;

const DEFAULT_PORT: u16 = 18090;
const DEFAULT_SETTINGS_PORT: u16 = 18091;

fn configured_port(default: u16) -> u16 {
    match std::env::var("MDMAIL_TEST_STALWART_PORT") {
        Ok(value) => value.parse::<u16>().ok().filter(|port| *port != 0)
            .expect("MDMAIL_TEST_STALWART_PORT must be a nonzero TCP port"),
        Err(std::env::VarError::NotPresent) => default,
        Err(error) => panic!("Could not read MDMAIL_TEST_STALWART_PORT: {error}"),
    }
}

fn endpoint(port: u16) -> String { format!("http://127.0.0.1:{port}") }

pub fn url() -> String { endpoint(configured_port(DEFAULT_PORT)) }

pub fn settings_port() -> u16 { configured_port(DEFAULT_SETTINGS_PORT) }

pub fn connect(user: &str, password: &str) -> Client { connect_at(configured_port(DEFAULT_PORT), user, password) }

pub fn connect_at(port: u16, user: &str, password: &str) -> Client {
    let mut client = match Client::connect(&endpoint(port), user, password) {
        Err(error) if error.contains("API address is not the server's own (localhost)") =>
            Client::connect(&format!("http://localhost:{port}"), user, password),
        result => result,
    }.expect("loopback fixture sign-in");
    point_to_fixture(&mut client.session, &client.base).expect("loopback fixture session endpoints");
    client.set_live_session(client.session.clone());
    client
}

pub fn refresh(client: &Client) -> Result<(), String> {
    client.refresh_session()?;
    let mut session = client.session_snapshot();
    point_to_fixture(&mut session, &client.base)?;
    client.set_live_session(session);
    Ok(())
}

fn point_to_fixture(session: &mut Value, base: &str) -> Result<(), String> {
    let host = format!("{base}/");
    let alias = if host.contains("127.0.0.1") { host.replace("127.0.0.1", "localhost") }
        else { host.replace("localhost", "127.0.0.1") };
    for key in ["apiUrl", "uploadUrl", "downloadUrl", "eventSourceUrl"] {
        let Some(address) = session[key].as_str() else { continue };
        // Older Stalwart fixtures advertised this default address without a public URL.
        let path = address.strip_prefix(&host).or_else(|| address.strip_prefix(&alias))
            .or_else(|| address.strip_prefix("https://localhost/"))
            .or_else(|| address.strip_prefix('/').filter(|path| !path.starts_with('/')))
            .ok_or_else(|| format!("The disposable Stalwart advertised an unexpected {key} origin."))?;
        session[key] = Value::String(format!("{host}{path}"));
    }
    Ok(())
}

#[test]
fn the_live_suite_pins_advertised_urls_to_the_selected_loopback_port() {
    let base = endpoint(18190);
    let mut session = serde_json::json!({
        "apiUrl":"http://localhost:18190/jmap/",
        "uploadUrl":"https://localhost/jmap/upload/{accountId}"
    });
    point_to_fixture(&mut session, &base).unwrap();
    assert_eq!(session["apiUrl"], "http://127.0.0.1:18190/jmap/");
    assert_eq!(session["uploadUrl"], "http://127.0.0.1:18190/jmap/upload/{accountId}");
    session["eventSourceUrl"] = serde_json::json!("http://127.0.0.1:18090/jmap/eventsource/");
    assert!(point_to_fixture(&mut session, &base).is_err());
}
