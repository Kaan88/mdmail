//! User-opened calendar links and files use the same instance handoff as mailto.
use std::path::PathBuf;

pub fn feed(raw: &str) -> Option<String> {
    let scheme = raw.split_once("://")?.0;
    if !(scheme.eq_ignore_ascii_case("webcal") || scheme.eq_ignore_ascii_case("webcals")) { return None; }
    let https = crate::cal_extra::normalize_feed_url(raw)?;
    let url = reqwest::Url::parse(&https).ok()?;
    url.host_str().filter(|_| url.username().is_empty() && url.password().is_none())?;
    Some(https)
}

pub fn calendar_file(raw: &str) -> Option<PathBuf> {
    if raw.chars().any(char::is_control) { return None; }
    let path = if raw.starts_with("file://") { reqwest::Url::parse(raw).ok()?.to_file_path().ok()? }
        else { PathBuf::from(raw) };
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    (path.is_absolute() && matches!(ext.as_str(), "ics" | "ical" | "ifb" | "icalendar")).then_some(path)
}

pub fn accepts(raw: &str) -> bool {
    crate::mailto::parse(raw).is_some() || feed(raw).is_some() || calendar_file(raw).is_some()
}

pub fn ask_before_open() -> bool {
    crate::settings::str_pref("protocolOpenMode", "active-session") == "new-tab"
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CalendarStatus { Unknown, Unregistered, Registered }

use std::sync::atomic::{AtomicU8, Ordering};

static CALENDAR_STATUS: AtomicU8 = AtomicU8::new(0);

pub fn calendar_status() -> CalendarStatus {
    match CALENDAR_STATUS.load(Ordering::Relaxed) {
        1 => CalendarStatus::Unregistered,
        2 => CalendarStatus::Registered,
        _ => CalendarStatus::Unknown,
    }
}

pub fn refresh_calendar_status() {
    #[cfg(windows)]
    let registered = registry::Registration::new("Software").registered();
    #[cfg(target_os = "macos")]
    let registered = crate::platform::macos::default_handler(true);
    #[cfg(not(any(windows, target_os = "macos")))]
    let registered = crate::mailto::desktop_dir().is_ok_and(|dir| dir.join("mdmail-calendar.desktop").is_file());
    CALENDAR_STATUS.store(if registered { 2 } else { 1 }, Ordering::Relaxed);
}

pub fn open_calendar_defaults() {
    #[cfg(windows)]
    crate::oauth::open_browser("ms-settings:defaultapps?registeredAppUser=mdmail%20Calendar");
}

pub fn register_calendar() -> Result<String, String> {
    #[cfg(windows)] {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        registry::Registration::new("Software").register(&exe)?;
        refresh_calendar_status();
        open_calendar_defaults();
        Ok("Choose mdmail Calendar for webcal links and .ics files in Windows Default apps.".into())
    }
    #[cfg(target_os = "macos")] {
        let result = crate::platform::macos::set_default(true);
        refresh_calendar_status();
        result
    }
    #[cfg(not(any(windows, target_os = "macos")))] {
        let exe = crate::platform::launcher_path();
        let dir = crate::mailto::desktop_dir()?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let entry = crate::mailto::desktop_entry(&exe.to_string_lossy()).replace("Name=mdmail", "Name=mdmail Calendar")
            .replace("x-scheme-handler/mailto;", "x-scheme-handler/webcal;x-scheme-handler/webcals;text/calendar;");
        std::fs::write(dir.join("mdmail-calendar.desktop"), entry).map_err(|e| e.to_string())?;
        let _ = std::process::Command::new("update-desktop-database").arg(&dir).status();
        refresh_calendar_status();
        Ok("mdmail Calendar is available in your desktop's default apps settings.".into())
    }
}

pub fn unregister_calendar() -> Result<String, String> {
    #[cfg(windows)]
    let result = registry::Registration::new("Software").remove();
    #[cfg(target_os = "macos")]
    let result: Result<(), String> = Err("Choose another handler in macOS to change calendar link and file defaults.".into());
    #[cfg(not(any(windows, target_os = "macos")))]
    let result = crate::mailto::desktop_dir().and_then(|dir| {
        match std::fs::remove_file(dir.join("mdmail-calendar.desktop")) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        let _ = std::process::Command::new("update-desktop-database").arg(dir).status();
        Ok(())
    });
    refresh_calendar_status();
    result.map(|()| "Calendar link registration removed.".into())
}

#[cfg(windows)]
mod registry {
    use std::path::Path;

    const URL: &str = "mdmail.Url.webcal";
    const FILE: &str = "mdmail.File.Calendar";
    const APP: &str = "mdmail Calendar";
    const CALENDAR: &str = r"mdmail\Calendar";
    const CAPS: &str = r"mdmail\Calendar\Capabilities";

    pub struct Registration<'a>(&'a str);

    impl<'a> Registration<'a> {
        pub fn new(root: &'a str) -> Self { Self(root) }

        fn key(&self, relative: &str) -> String { format!(r"{}\{relative}", self.0) }
        fn class(&self, id: &str) -> String { self.key(&format!(r"Classes\{id}")) }

        pub fn registered(&self) -> bool {
            use crate::platform::win::read_string;
            let caps = self.key(CAPS);
            read_string(&self.key("RegisteredApplications"), Some(APP)).as_deref() == Some(caps.as_str())
                && [URL, FILE].iter().all(|id| read_string(&format!(r"{}\shell\open\command", self.class(id)), None).is_some())
        }

        pub fn register(&self, exe: &Path) -> Result<(), String> {
            use crate::platform::win::set_string_in;
            let write = |key: &str, name: &str, value: &str| set_string_in(key, name, Some(value));
            for (id, title) in [(URL, "mdmail calendar link"), (FILE, "iCalendar file in mdmail")] {
                let class = self.class(id);
                write(&class, "", title)?;
                if id == URL { write(&class, "URL Protocol", "")?; }
                write(&format!(r"{class}\DefaultIcon"), "", &format!("\"{}\",0", exe.display()))?;
                write(&format!(r"{class}\shell\open\command"), "", &format!("\"{}\" \"%1\"", exe.display()))?;
            }
            let caps = self.key(CAPS);
            write(&caps, "ApplicationName", APP)?;
            write(&caps, "ApplicationDescription", "Open calendars in mdmail")?;
            for scheme in ["webcal", "webcals"] { write(&format!(r"{caps}\URLAssociations"), scheme, URL)?; }
            for ext in [".ics", ".ical", ".ifb", ".icalendar"] { write(&format!(r"{caps}\FileAssociations"), ext, FILE)?; }
            write(&self.key("RegisteredApplications"), APP, &caps)
        }

        pub fn remove(&self) -> Result<(), String> {
            use crate::platform::win::{delete_empty_registry_key, delete_registry_tree, set_string_in};
            let results = [
                set_string_in(&self.key("RegisteredApplications"), APP, None),
                delete_registry_tree(&self.key(CAPS)),
                delete_registry_tree(&self.class(URL)),
                delete_registry_tree(&self.class(FILE)),
                delete_empty_registry_key(&self.key(CALENDAR)),
            ];
            results.into_iter().collect()
        }
    }

    #[cfg(test)]
    #[test]
    #[ignore = "uses a random temporary HKCU subkey"]
    fn calendar_registration_round_trip_in_scratch_hkcu() {
        use crate::platform::win::{delete_registry_tree, read_string, set_string_in};
        let mut bytes = [0u8; 16];
        getrandom::getrandom(&mut bytes).unwrap();
        let id = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let root = format!(r"Software\mdmail-test-{id}");
        struct Cleanup(String);
        impl Drop for Cleanup { fn drop(&mut self) { let _ = delete_registry_tree(&self.0); } }
        let _cleanup = Cleanup(root.clone());
        let r = Registration::new(&root);
        assert!(!r.registered());
        let applications = r.key("RegisteredApplications");
        let calendar = r.key(CALENDAR);
        set_string_in(&applications, "Unrelated test application", Some("unchanged")).unwrap();
        set_string_in(&calendar, "Unrelated setting", Some("unchanged")).unwrap();
        r.register(Path::new(r"C:\Temp\mdmail-test.exe")).unwrap();
        assert!(r.registered());
        assert_eq!(read_string(&format!(r"{}\URLAssociations", r.key(CAPS)), Some("webcal")).as_deref(), Some(URL));
        assert_eq!(read_string(&format!(r"{}\FileAssociations", r.key(CAPS)), Some(".ics")).as_deref(), Some(FILE));
        r.remove().unwrap();
        assert!(!r.registered());
        assert!(read_string(&applications, Some(APP)).is_none());
        assert!(read_string(&r.key(CAPS), Some("ApplicationName")).is_none());
        assert!(read_string(&r.class(URL), None).is_none() && read_string(&r.class(FILE), None).is_none());
        assert_eq!(read_string(&applications, Some("Unrelated test application")).as_deref(), Some("unchanged"));
        assert_eq!(read_string(&calendar, Some("Unrelated setting")).as_deref(), Some("unchanged"));
        set_string_in(&calendar, "Unrelated setting", None).unwrap();
        r.remove().unwrap();
        use windows::core::PCWSTR;
        use windows::Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*};
        let key: Vec<u16> = calendar.encode_utf16().chain([0]).collect();
        let mut opened = HKEY::default();
        let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), None, KEY_READ, &mut opened) };
        if status.is_ok() { unsafe { let _ = RegCloseKey(opened); } }
        assert_eq!(status, ERROR_FILE_NOT_FOUND);
        delete_registry_tree(&root).unwrap();
        assert!(read_string(&applications, Some("Unrelated test application")).is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_calendar_links_and_files_from_arbitrary_launch_targets() {
        assert_eq!(feed("WEBCAL://calendar.example/feed"), Some("https://calendar.example/feed".into()));
        assert!(!accepts("webcal://name:pass@calendar.example/feed"));
        assert!(!accepts("https://calendar.example/feed.ics"));
        assert!(!accepts("relative.ics"));
        assert!(accepts("mailto:alice@example.com"));
        assert!(accepts(&std::env::temp_dir().join("An Event.ICS").to_string_lossy()));
    }
}
