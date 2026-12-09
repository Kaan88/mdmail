//! "Use your mail in other apps" (Password & sign-in, Bulwark's `mail-apps-setup.tsx`): the user
//! name, the IMAP and SMTP servers with port and encryption, and the CalDAV, CardDAV and WebDAV
//! addresses a phone or desktop mail app needs. They come from the server's own autoconfig
//! document (`/.well-known/autoconfig/mail/config-v1.1.xml`, which Stalwart serves without
//! sign-in); when it has none, only the user name shows, with a line saying so.

use crate::ui_types::SettingRow;

#[derive(Clone, Debug, PartialEq)]
pub struct Endpoint { pub host: String, pub port: u16, pub security: &'static str }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MailApps {
    pub username: String,
    pub imap: Vec<Endpoint>,
    pub smtp: Vec<Endpoint>,
    pub caldav: Option<String>,
    pub carddav: Option<String>,
    pub webdav: Option<String>,
}

impl MailApps {
    pub fn is_empty(&self) -> bool {
        self.imap.is_empty() && self.smtp.is_empty() && self.caldav.is_none() && self.carddav.is_none() && self.webdav.is_none()
    }
}

fn security(raw: &str) -> &'static str {
    match raw.trim().to_ascii_uppercase().as_str() { "SSL" | "TLS" => "SSL/TLS", "STARTTLS" => "STARTTLS", _ => "No encryption" }
}

fn unescape(s: &str) -> String {
    s.trim().replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// The text of the first `<tag>` in `block`.
fn tag(block: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let at = block.find(&open)? + open.len();
    let end = block[at..].find(&format!("</{name}>"))? + at;
    let v = unescape(&block[at..end]);
    (!v.is_empty()).then_some(v)
}

/// Each `<element type="kind">…</element>` of the document.
fn blocks<'a>(xml: &'a str, element: &str, kind: &str) -> Vec<&'a str> {
    let open = format!("<{element} type=\"{kind}\"");
    let close = format!("</{element}>");
    let mut out = vec![];
    let mut rest = xml;
    while let Some(at) = rest.find(&open) {
        let after = &rest[at..];
        let Some(end) = after.find(&close) else { break };
        out.push(&after[..end]);
        rest = &after[end + close.len()..];
    }
    out
}

fn endpoints(xml: &str, element: &str, kind: &str) -> Vec<Endpoint> {
    blocks(xml, element, kind).into_iter().filter_map(|b| {
        let host = tag(b, "hostname")?;
        let port = tag(b, "port")?.parse::<u16>().ok().filter(|p| *p > 0)?;
        Some(Endpoint { host, port, security: security(&tag(b, "socketType").unwrap_or_default()) })
    }).collect()
}

fn dav(xml: &str, element: &str, kind: &str) -> Option<String> {
    let url = blocks(xml, element, kind).into_iter().find_map(|b| tag(b, "serverURL"))?;
    (url.starts_with("https://") || url.starts_with("http://")).then_some(url)
}

/// Fills the autoconfig placeholders from the address the document was asked for; a user name with
/// a placeholder left over is dropped.
fn fill(value: &str, address: &str) -> Option<String> {
    let (local, domain) = address.rsplit_once('@').filter(|(l, _)| !l.is_empty())?;
    let out = value.replace("%EMAILADDRESS%", address).replace("%EMAILLOCALPART%", local).replace("%EMAILDOMAIN%", domain);
    (!out.contains('%')).then_some(out)
}

/// Reads a Mozilla autoconfig document. `None` for anything that is not a `clientConfig` with at
/// least one server.
pub fn parse(xml: &str, address: &str) -> Option<MailApps> {
    if !xml.contains("<clientConfig") { return None; }
    let imap = endpoints(xml, "incomingServer", "imap");
    let smtp = endpoints(xml, "outgoingServer", "smtp");
    let username = blocks(xml, "incomingServer", "imap").into_iter().chain(blocks(xml, "outgoingServer", "smtp"))
        .find_map(|b| tag(b, "username")).and_then(|u| fill(&u, address)).unwrap_or_else(|| address.to_string());
    let apps = MailApps { username, imap, smtp, caldav: dav(xml, "calendar", "caldav"), carddav: dav(xml, "addressBook", "carddav"), webdav: dav(xml, "fileShare", "webdav") };
    (!apps.is_empty()).then_some(apps)
}

pub fn config_url(base: &str, address: &str) -> String {
    let enc: String = address.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
        _ => format!("%{b:02X}"),
    }).collect();
    format!("{}/.well-known/autoconfig/mail/config-v1.1.xml?emailaddress={enc}", base.trim_end_matches('/'))
}

/// Asks the server for its document. `None` when it has none or cannot be reached.
pub fn fetch(base: &str, address: &str) -> Option<MailApps> {
    if !address.contains('@') { return None; }
    let http = reqwest::blocking::Client::builder().redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(10)).build().ok()?;
    let resp = crate::redirect::send(&config_url(base, address), true, |url| http.get(url)).ok()?;
    if !resp.status().is_success() { return None; }
    parse(&resp.text().ok()?, address)
}

/// The rows of the panel: each address with its Copy button (`server.sec.mailapp.copy:<n>`; `copy_list`
/// gives the text behind number n).
pub fn rows(apps: &Option<MailApps>, user: &str, loading: bool) -> Vec<SettingRow> {
    let row = |kind: &str, key: &str, label: &str, desc: &str, text: &str| SettingRow {
        kind: kind.into(), key: key.into(), label: label.into(), desc: desc.into(), options: vec![], index: 0, on: false, text: text.into() };
    let mut out = vec![row("section", "", "Use your mail in other apps", "Thunderbird, Apple Mail, Outlook and phone mail apps can use these settings. For the password, use an app password, not your normal one. You can create one below.", "")];
    let shown = apps.as_ref().map(|a| a.username.as_str()).filter(|u| !u.is_empty()).unwrap_or(user);
    if !shown.is_empty() {
        out.push(row("button", "server.sec.mailapp.copy:0", &format!("User name: {shown}"), "", "Copy"));
    }
    match apps {
        Some(_) => for (i, (label, detail, _)) in copy_list(apps, user).into_iter().enumerate().skip(1) {
            out.push(row("button", &format!("server.sec.mailapp.copy:{i}"), &label, &detail, "Copy"));
        },
        None => out.push(row("value", "", if loading { "Reading the settings from your mail server\u{2026}" } else {
            "Your mail server didn't share its server names for other apps. Ask your administrator for them." }, "", "")),
    }
    out
}

/// (label, detail, copied text) of each copy button, the user name first. Number n here is the
/// n of `server.sec.mailapp.copy:n`.
pub fn copy_list(apps: &Option<MailApps>, user: &str) -> Vec<(String, String, String)> {
    let mut out = vec![];
    let name = apps.as_ref().map(|a| a.username.as_str()).filter(|u| !u.is_empty()).unwrap_or(user);
    out.push(("User name".to_string(), String::new(), name.to_string()));
    let Some(a) = apps else { return out };
    let ends = |list: &[Endpoint], what: &str, out: &mut Vec<(String, String, String)>| for e in list {
        out.push((format!("{what}: {}", e.host), format!("Port {}, {}", e.port, e.security), e.host.clone()));
    };
    ends(&a.imap, "Incoming mail (IMAP)", &mut out);
    ends(&a.smtp, "Outgoing mail (SMTP)", &mut out);
    for (what, url) in [("Calendars (CalDAV)", &a.caldav), ("Contacts (CardDAV)", &a.carddav), ("Files (WebDAV)", &a.webdav)] {
        if let Some(u) = url { out.push((format!("{what}: {u}"), String::new(), u.clone())); }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<clientConfig version="1.1">
	<emailProvider id="example.test">
		<domain>example.test</domain>
		<outgoingServer type="smtp">
			<hostname>mail.example.test</hostname>
			<port>465</port>
			<socketType>SSL</socketType>
			<username>%EMAILADDRESS%</username>
		</outgoingServer>
		<incomingServer type="imap">
			<hostname>mail.example.test</hostname>
			<port>143</port>
			<socketType>STARTTLS</socketType>
			<username>%EMAILADDRESS%</username>
		</incomingServer>
		<incomingServer type="imap">
			<hostname>mail.example.test</hostname>
			<port>993</port>
			<socketType>SSL</socketType>
			<username>%EMAILADDRESS%</username>
		</incomingServer>
		<incomingServer type="pop3">
			<hostname>pop.example.test</hostname>
			<port>995</port>
			<socketType>SSL</socketType>
		</incomingServer>
	</emailProvider>
	<addressBook type="carddav"><username>%EMAILADDRESS%</username><serverURL>https://mail.example.test/dav/card</serverURL></addressBook>
	<calendar type="caldav"><username>%EMAILADDRESS%</username><serverURL>https://mail.example.test/dav/cal</serverURL></calendar>
	<fileShare type="webdav"><serverURL>https://mail.example.test/dav/file</serverURL></fileShare>
	<clientConfigUpdate url="https://autoconfig.example.test/mail/config-v1.1.xml"></clientConfigUpdate>
</clientConfig>"#;

    #[test]
    fn stalwarts_document_gives_hosts_ports_and_dav_addresses() {
        let a = parse(XML, "ann@example.test").unwrap();
        assert_eq!(a.username, "ann@example.test");
        assert_eq!(a.imap, vec![
            Endpoint { host: "mail.example.test".into(), port: 143, security: "STARTTLS" },
            Endpoint { host: "mail.example.test".into(), port: 993, security: "SSL/TLS" }]);
        assert_eq!(a.smtp, vec![Endpoint { host: "mail.example.test".into(), port: 465, security: "SSL/TLS" }]);
        assert_eq!(a.caldav.as_deref(), Some("https://mail.example.test/dav/cal"));
        assert_eq!(a.carddav.as_deref(), Some("https://mail.example.test/dav/card"));
        assert_eq!(a.webdav.as_deref(), Some("https://mail.example.test/dav/file"));
    }

    #[test]
    fn something_that_is_not_a_config_or_has_no_server_is_nothing() {
        assert!(parse("<html>not found</html>", "ann@example.test").is_none());
        assert!(parse("<clientConfig version=\"1.1\"><emailProvider id=\"x\"></emailProvider></clientConfig>", "ann@example.test").is_none());
        let bad_port = XML.replace("<port>465</port>", "<port>0</port>");
        assert!(parse(&bad_port, "ann@example.test").unwrap().smtp.is_empty());
        let odd_dav = XML.replace("https://mail.example.test/dav/cal", "javascript:alert(1)");
        assert!(parse(&odd_dav, "ann@example.test").unwrap().caldav.is_none());
    }

    #[test]
    fn the_address_asked_for_is_encoded_and_a_login_name_without_at_is_not_asked() {
        assert_eq!(config_url("https://mail.example.test/", "a+b@example.test"),
            "https://mail.example.test/.well-known/autoconfig/mail/config-v1.1.xml?emailaddress=a%2Bb%40example.test");
        assert!(fetch("https://mail.example.test", "ann").is_none());
    }

    #[test]
    fn the_rows_have_a_copy_button_per_address_and_say_so_when_the_server_shares_none() {
        let apps = parse(XML, "ann@example.test");
        let list = copy_list(&apps, "ann@example.test");
        assert_eq!(list.len(), 1 + 2 + 1 + 3);
        assert_eq!(list[0].2, "ann@example.test");
        assert_eq!(list[2].0, "Incoming mail (IMAP): mail.example.test");
        assert_eq!(list[2].1, "Port 993, SSL/TLS");
        let rows = rows(&apps, "ann@example.test", false);
        assert_eq!(rows.iter().filter(|r| r.key.starts_with("server.sec.mailapp.copy:")).count(), list.len());
        assert!(rows.iter().all(|r| r.kind != "value"));
        let none = rows_without();
        assert!(none.iter().any(|r| r.label.contains("didn't share")));
        assert_eq!(none.iter().filter(|r| r.key.starts_with("server.sec.mailapp.copy:")).count(), 1, "the user name only");
    }

    fn rows_without() -> Vec<SettingRow> { rows(&None, "ann@example.test", false) }
}
