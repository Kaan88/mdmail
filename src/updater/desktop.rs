//! Bundled macOS and Linux updates. The Windows Hub/Inno updater lives in `updater.rs`.
use mdshared_app::{relaunch, updater as toolkit};
use std::{
    io::Read,
    path::PathBuf,
    sync::{LazyLock, Mutex},
    time::Duration,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const CHECK_EVERY: Duration = Duration::from_secs(4 * 60 * 60);
pub const NOT_THIS_PROFILE: &str =
    "Updates are installed by the default mdmail profile, not this one.";
const RELEASES: &str = "https://github.com/Kaan88/mdmail/releases";
const APP: toolkit::App = toolkit::App {
    name: "mdmail",
    version: VERSION,
    manifest_url: "https://github.com/Kaan88/mdmail/releases/latest/download/mdmail-update.txt",
    manifest_env: "MDMAIL_UPDATE_MANIFEST",
    engine: None,
    extras: &[],
    uninstall_key: None,
};

enum Update {
    Idle,
    Checking,
    Current,
    Available(toolkit::Offer),
    Installing,
    Installed {
        version: String,
        target: PathBuf,
        restart: bool,
    },
    Failed(String),
}

static UPDATE: Mutex<Update> = Mutex::new(Update::Idle);
static FILES: LazyLock<Option<toolkit::Files>> = LazyLock::new(|| toolkit::installed_files(&APP));

pub fn enabled() -> bool {
    crate::profile::is_default(crate::profile::current())
}

pub fn on_start() {
    if let Some(files) = FILES.as_ref() {
        toolkit::clean_up(files);
    }
}

pub fn download_page() -> String {
    match &*UPDATE.lock().unwrap() {
        Update::Available(offer) => format!("{RELEASES}/tag/v{}", offer.version),
        _ => RELEASES.to_owned(),
    }
}

pub fn about() -> (&'static str, &'static str, String) {
    const CHECK: &str = "desktop.update.check";
    const INSTALL: &str = "desktop.update.restart";
    match &*UPDATE.lock().unwrap() {
        Update::Idle => (CHECK, "Check now", "Check for a newer version".into()),
        Update::Checking => (CHECK, "Checking…", "Checking for updates".into()),
        Update::Current => (CHECK, "Check now", "Up to date".into()),
        Update::Available(offer) if FILES.is_some() => (
            INSTALL,
            "Install update",
            format!("Version {} is available", offer.version),
        ),
        Update::Available(offer) => (
            "desktop.update.download",
            "Download",
            format!("Version {} is available", offer.version),
        ),
        Update::Installing => (INSTALL, "Installing…", "Preparing the update".into()),
        Update::Installed { version, .. } => (
            INSTALL,
            "Restart",
            format!("Version {version} is installed"),
        ),
        Update::Failed(message) => (CHECK, "Check now", message.clone()),
    }
}

pub fn check(manual: bool) {
    if !enabled() || (!manual && !crate::settings::bool_pref("desktop.autoUpdate", true)) {
        return;
    }
    {
        let mut state = UPDATE.lock().unwrap();
        if matches!(
            *state,
            Update::Checking | Update::Installing | Update::Installed { .. }
        ) {
            return;
        }
        *state = Update::Checking;
    }
    std::thread::spawn(move || {
        *UPDATE.lock().unwrap() = match offer() {
            Ok(Some(offer)) => Update::Available(offer),
            Ok(None) => Update::Current,
            Err(error) if manual => Update::Failed(error),
            Err(_) => Update::Idle,
        };
        crate::ui::post::hop(|shell, cx| shell.refresh_update_settings(cx));
    });
}

fn offer() -> Result<Option<toolkit::Offer>, String> {
    toolkit::check(&APP, &fetch).map(|offer| offer.filter(|offer| !offer.version.is_prerelease()))
}

fn fetch(url: &str, cap: usize, timeout: Duration) -> Result<Vec<u8>, String> {
    let url = reqwest::Url::parse(url).map_err(|e| e.to_string())?;
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !url.path().starts_with("/Kaan88/mdmail/releases/")
    {
        return Err("The update URL is outside mdmail's GitHub releases.".into());
    }
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .timeout(timeout)
        .user_agent(concat!("mdmail/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?;
    if response.content_length().is_some_and(|n| n > cap as u64) {
        return Err("The update download is too large.".into());
    }
    let mut bytes = Vec::new();
    response
        .take(cap as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > cap {
        return Err("The update download is too large.".into());
    }
    Ok(bytes)
}

pub fn install_now() -> Result<(), String> {
    if !enabled() {
        return Err(NOT_THIS_PROFILE.into());
    }
    let mut state = UPDATE.lock().unwrap();
    if matches!(*state, Update::Installed { .. }) {
        drop(state);
        request_restart();
        return Ok(());
    }
    let Update::Available(available) = &*state else {
        return Err("There is no update ready to install.".into());
    };
    let files = FILES
        .as_ref()
        .ok_or("This copy of mdmail cannot update in place.")?;
    let target = relaunch::target(Some(files)).ok_or("The mdmail installation has moved.")?;
    let approved = available.clone();
    *state = Update::Installing;
    std::thread::spawn(move || {
        let install = || {
            if offer()?.as_ref() != Some(&approved) {
                return Err("The release changed. Check again before installing.".to_owned());
            }
            let _lock = crate::platform::unix_instance::begin_update()?;
            toolkit::install(&approved, files, &fetch)
        };
        let next = match install() {
            Ok(()) => Update::Installed {
                version: approved.version.to_string(),
                target,
                restart: false,
            },
            Err(error) => Update::Failed(error),
        };
        let installed = matches!(next, Update::Installed { .. });
        *UPDATE.lock().unwrap() = next;
        if installed {
            request_restart();
        } else {
            crate::ui::post::hop(|shell, cx| shell.refresh_update_settings(cx));
        }
    });
    Ok(())
}

fn request_restart() {
    crate::ui::post::hop(|shell, cx| {
        if let Update::Installed { restart, .. } = &mut *UPDATE.lock().unwrap() {
            *restart = true;
        }
        shell.refresh_update_settings(cx);
        shell.quit_for_update(cx);
    });
}

pub fn cancel_restart() {
    if let Update::Installed { restart, .. } = &mut *UPDATE.lock().unwrap() {
        *restart = false;
    }
}

pub fn restart_after_quit() -> std::io::Result<()> {
    if let Update::Installed {
        target,
        restart: true,
        ..
    } = &*UPDATE.lock().unwrap()
    {
        relaunch::spawn(target)?;
    }
    Ok(())
}
