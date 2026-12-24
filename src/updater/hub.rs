//! `hub.txt`, the Windows setup manifest that `tools/write-hub-txt.ps1` writes for every release. The
//! name is that of Hub, a retired launcher; it stays because installed copies read it.
use mdshared_app::update::{Version, MAX_NOTES_BYTES};
use std::collections::HashMap;

pub(super) const RELEASES: &str = "https://github.com/Kaan88/mdmail/releases";
pub(super) const FEED: &str = "https://github.com/Kaan88/mdmail/releases/latest/download/hub.txt";
pub(super) const FETCH_CAP: u64 = 64 * 1024;
const MAX_SETUP_BYTES: u64 = 8 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Asset {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug)]
pub(super) struct Offer {
    pub version: Version,
    pub asset: Asset,
}

impl Offer {
    pub fn release_page(&self) -> String { format!("{RELEASES}/tag/v{}", self.version) }
}

/// The format has several platforms and package kinds. The updater only consumes
/// the Windows x64 per-user setup format emitted by mdmail's release workflow.
pub(super) fn parse(bytes: &[u8]) -> Result<Offer, String> {
    if bytes.len() > 16 * 1024 { return Err("hub.txt is too large.".into()); }
    let text = std::str::from_utf8(bytes).map_err(|_| "hub.txt is not UTF-8.")?;
    if text.lines().count() > 128 { return Err("hub.txt has too many lines.".into()); }
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    if lines.next().and_then(|l| l.split_once(':')).map(|(k, v)| (k.trim(), v.trim())) != Some(("hub", "1")) {
        return Err("hub.txt is missing its hub: 1 header.".into());
    }
    let mut fields = HashMap::new();
    for line in lines {
        let (key, value) = line.split_once(':').ok_or("Malformed hub.txt entry.")?;
        let key = key.trim();
        let value = value.trim();
        if !matches!(key, "app" | "version" | "date" | "notes" | "notes.file"
            | "windows-x86_64.kind" | "windows-x86_64.exe" | "windows-x86_64.uninstall"
            | "windows-x86_64.wait" | "windows-x86_64.setup" | "windows-x86_64.setup.url"
            | "windows-x86_64.setup.sha256" | "windows-x86_64.setup.size"
            | "windows-x86_64.setup.silent" | "windows-x86_64.setup.scope")
        {
            return Err("Unknown key in mdmail hub.txt.".into());
        }
        if fields.insert(key, value).is_some() { return Err("Duplicate key in hub.txt.".into()); }
    }
    let get = |key| fields.get(key).copied();
    if get("app") != Some("mdmail") { return Err("hub.txt is for a different app.".into()); }
    let version = Version::parse(get("version").ok_or("hub.txt is missing a version.")?).map_err(|e| e.to_string())?;
    if get("date").is_some_and(|date| {
        chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()
            .is_none_or(|parsed| parsed.format("%Y-%m-%d").to_string() != date)
    }) || get("notes").is_some_and(|notes| notes.len() > MAX_NOTES_BYTES || notes.chars().any(char::is_control))
        || get("notes.file").is_some_and(|name| name != format!("release-notes-{version}.md"))
    {
        return Err("Invalid release metadata in hub.txt.".into());
    }
    if get("windows-x86_64.kind") != Some("setup")
        || get("windows-x86_64.setup.scope") != Some("user")
        || get("windows-x86_64.setup.silent") != Some("/VERYSILENT /SUPPRESSMSGBOXES /NORESTART")
        || get("windows-x86_64.exe").is_some_and(|exe| exe != "mdmail.exe")
        || get("windows-x86_64.uninstall").is_some_and(|key| key != "{ACE04D99-4564-4E70-9A43-FE47A6A0E3B5}_is1")
        || get("windows-x86_64.wait").is_some_and(|wait| {
            let entries: Vec<_> = wait.split(',').map(str::trim).collect();
            !matches!(entries.as_slice(), ["mdmail.exe"] | ["mdmail.exe", "barbican.exe"])
        })
    {
        return Err("hub.txt does not describe mdmail's per-user setup.".into());
    }
    let name = format!("mdmail-Setup-{version}.exe");
    let url = format!("{RELEASES}/download/v{version}/{name}");
    if get("windows-x86_64.setup") != Some(name.as_str()) || get("windows-x86_64.setup.url") != Some(url.as_str()) {
        return Err("hub.txt names an unexpected installer URL or file.".into());
    }
    let sha256 = get("windows-x86_64.setup.sha256").filter(|hash| {
        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }).ok_or("hub.txt has an invalid installer SHA-256.")?.to_string();
    let size = get("windows-x86_64.setup.size").filter(|size| size.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|size| size.parse().ok()).filter(|size| (1..=MAX_SETUP_BYTES).contains(size))
        .ok_or("hub.txt has an invalid installer size.")?;
    Ok(Offer { version, asset: Asset { url, sha256, size } })
}
