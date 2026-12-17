//! The toast app id's icon (HKCU\Software\Classes\AppUserModelId\mdmail.Mail, value IconUri) as
//! both installers register it. Windows' notification host (ShellExperienceHost) reads the whole
//! IconUri file into memory twice for every notification and never frees it: with the 52 MiB exe
//! registered it grew by about 104 MiB per notification (16 GiB in three days, build 26300); a PNG
//! padded to 8 MiB leaked 2 x 8 MiB per notification the same way, and the 2 KiB PNG nothing
//! measurable. So the icon is a small PNG next to the exe, the installers write it on every
//! install (an update replaces an exe value an older version left), the uninstallers remove it,
//! and nothing anywhere may register an exe as the icon.
use std::path::{Path, PathBuf};

/// The most the notification icon may weigh: every notification keeps two copies of it.
const ICON_CAP: u64 = 16 * 1024;
/// The installed file name both installers use.
const ICON_NAME: &str = "notification-icon.png";
/// The toast app id (src/platform/win.rs APP_ID; spelled out so this runs on every system).
const APP_ID: &str = "mdmail.Mail";

#[cfg(windows)]
#[test]
fn the_app_id_is_the_one_the_app_uses() { assert_eq!(APP_ID, crate::platform::win::APP_ID); }

fn root() -> &'static Path { Path::new(env!("CARGO_MANIFEST_DIR")) }

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// The value of `#define <name> "<value>"` in the Inno script.
fn iss_define(iss: &str, name: &str) -> String {
    let start = format!("#define {name} ");
    let line = iss.lines().find(|l| l.trim_start().starts_with(&start)).unwrap_or_else(|| panic!("mdmail.iss has no #define {name}"));
    line.trim_start()[start.len()..].trim().trim_matches('"').to_string()
}

/// The lines of one `[Section]` of the Inno script, comments left out.
fn iss_section<'a>(iss: &'a str, section: &str) -> Vec<&'a str> {
    let head = format!("[{section}]");
    iss.lines()
        .skip_while(|l| l.trim() != head)
        .skip(1)
        .take_while(|l| !l.trim_start().starts_with('['))
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with(';'))
        .collect()
}

/// `Name: "value"` of one Inno entry line.
fn iss_param<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    line.split(';').find_map(|p| {
        let (k, v) = p.split_once(':')?;
        (k.trim().eq_ignore_ascii_case(name)).then(|| v.trim().trim_matches('"'))
    })
}

/// The attribute `name="..."` of an XML element's text.
fn xml_attr<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    let at = element.find(&format!(" {name}=\""))? + name.len() + 3;
    Some(&element[at..at + element[at..].find('"')?])
}

/// The icon file the Inno script installs, from the repository.
fn inno_icon_source() -> PathBuf {
    let iss = read("packaging/inno/mdmail.iss");
    let rel = iss_define(&iss, "NotifyIconSource").replace('\\', "/");
    root().join("packaging/inno").join(rel)
}

#[test]
fn the_notification_icon_is_a_small_square_png() {
    let path = inno_icon_source();
    assert!(!path.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")), "the notification icon must not be an exe: {}", path.display());
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert!(bytes.len() as u64 <= ICON_CAP,
        "{} is {} bytes: every notification keeps two copies of the icon file in Windows' notification host, keep it at most {ICON_CAP}",
        path.display(), bytes.len());
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "{} is not a PNG", path.display());
    assert_eq!(&bytes[12..16], b"IHDR");
    let w = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    assert_eq!(w, h, "the icon is square");
    // the header icon is 16 effective pixels: 32 covers 200 % scaling, 256 is plenty for any
    assert!((32..=256).contains(&w), "the icon is {w} px");
}

#[test]
fn inno_installs_the_png_and_registers_it_as_the_icon() {
    let iss = read("packaging/inno/mdmail.iss");
    assert_eq!(iss_define(&iss, "NotifyIcon"), ICON_NAME);
    assert_eq!(iss_define(&iss, "ToastId"), APP_ID);

    // in the payload, next to the exe, and removed by the uninstaller (no uninsneveruninstall)
    let files = iss_section(&iss, "Files");
    let icon: Vec<_> = files.iter().filter(|l| iss_param(l, "DestName") == Some("{#NotifyIcon}")).collect();
    assert_eq!(icon.len(), 1, "one [Files] entry installs the notification icon: {files:#?}");
    let icon = icon[0];
    assert_eq!(iss_param(icon, "Source"), Some("{#NotifyIconSource}"));
    assert_eq!(iss_param(icon, "DestDir"), Some("{app}"));
    for conditional in ["Check", "Tasks", "Components"] { assert_eq!(iss_param(icon, conditional), None, "the icon is always installed"); }
    let flags = iss_param(icon, "Flags").unwrap_or("");
    for f in ["uninsneveruninstall", "onlyifdoesntexist", "dontcopy"] { assert!(!flags.contains(f), "the icon entry has {f}"); }

    // the registration: the PNG, written on every install so an update replaces an older exe value,
    // and the key removed on uninstall
    let reg = iss_section(&iss, "Registry");
    let key = |l: &&&str| iss_param(l, "Subkey") == Some(r"Software\Classes\AppUserModelId\{#ToastId}");
    let icon_uri: Vec<_> = reg.iter().filter(key).filter(|l| iss_param(l, "ValueName") == Some("IconUri")).collect();
    assert_eq!(icon_uri.len(), 1, "one IconUri value: {reg:#?}");
    let icon_uri = icon_uri[0];
    assert_eq!(iss_param(icon_uri, "Root"), Some("HKCU"));
    assert_eq!(iss_param(icon_uri, "ValueType"), Some("string"));
    assert_eq!(iss_param(icon_uri, "ValueData"), Some(r"{app}\{#NotifyIcon}"));
    for conditional in ["Check", "Tasks", "Components"] { assert_eq!(iss_param(icon_uri, conditional), None, "IconUri is written on every install"); }
    let flags = iss_param(icon_uri, "Flags").unwrap_or("");
    for f in ["createvalueifdoesntexist", "dontcreatekey", "uninsneveruninstall"] {
        assert!(!flags.contains(f), "IconUri has {f}: an update must overwrite an exe value an older install left");
    }
    let display: Vec<_> = reg.iter().filter(key).filter(|l| iss_param(l, "ValueName") == Some("DisplayName")).collect();
    assert_eq!(display.len(), 1);
    assert!(iss_param(display[0], "Flags").unwrap_or("").contains("uninsdeletekey"), "the uninstaller deletes the app id key");
}

#[test]
fn the_msi_installs_the_png_and_registers_it_as_the_icon() {
    let wxs = read("wix/main.wxs");
    // the file, in a component the feature installs
    let file = wxs.lines().find(|l| l.contains("<File ") && l.contains(&format!("Name=\"{ICON_NAME}\""))).expect("main.wxs installs the notification icon");
    let source = xml_attr(file, "Source").unwrap().replace('\\', "/");
    assert_eq!(root().join(&source).canonicalize().unwrap(), inno_icon_source().canonicalize().unwrap(), "both installers ship the same file");
    let before = &wxs[..wxs.find(file).unwrap()];
    let component = &before[before.rfind("<Component ").unwrap()..];
    let id = xml_attr(component, "Id").unwrap();
    assert!(before.rfind("<DirectoryRef Id=\"APPLICATIONFOLDER\">") > before.rfind("</DirectoryRef>"), "the icon goes next to the exe");
    assert!(wxs.contains(&format!("<ComponentRef Id=\"{id}\" />")), "the feature installs component {id}");

    // the registration, under the key the uninstall removes; a major upgrade rewrites it
    let uri = wxs.lines().find(|l| l.contains("<RegistryValue ") && l.contains("Name=\"IconUri\"")).expect("main.wxs registers IconUri");
    assert_eq!(xml_attr(uri, "Value"), Some("[APPLICATIONFOLDER]notification-icon.png"));
    assert_eq!(xml_attr(uri, "Type"), Some("string"));
    let key = &wxs[..wxs.find(uri).unwrap()];
    let key = &key[key.rfind("<RegistryKey ").unwrap()..];
    assert_eq!(xml_attr(key, "Key"), Some(format!(r"Software\Classes\AppUserModelId\{APP_ID}").as_str()));
    assert_eq!(xml_attr(key, "Root"), Some("HKCU"));
    assert_eq!(xml_attr(key, "ForceDeleteOnUninstall"), Some("yes"));
    assert!(wxs.contains("<MajorUpgrade "), "an upgrade replaces the old registration");
}

/// Every text file of the repository (target, .git and dependency folders left out).
fn text_files(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if !matches!(name.as_str(), "target" | ".git" | "node_modules" | "dist") { text_files(&p, out); }
            continue;
        }
        if e.metadata().is_ok_and(|m| m.len() > 4 << 20) { continue; }
        if let Ok(s) = std::fs::read_to_string(&p) { out.push((p, s)); }
    }
}

#[test]
fn nothing_registers_an_exe_as_the_notification_icon() {
    let this = root().join("src").join("packaging_tests.rs");
    let mut files = vec![];
    text_files(root(), &mut files);
    assert!(files.iter().any(|(p, _)| p.ends_with("mdmail.iss")) && files.iter().any(|(p, _)| p.ends_with("main.wxs")), "the walk reaches the installers");
    let mut bad = vec![];
    for (path, text) in files.iter().filter(|(p, _)| *p != this) {
        for (n, line) in text.lines().enumerate() {
            let l = line.to_ascii_lowercase();
            if l.contains("iconuri") && (l.contains(".exe") || l.contains("appexe")) {
                bad.push(format!("{}:{}: {}", path.strip_prefix(root()).unwrap_or(path).display(), n + 1, line.trim()));
            }
        }
    }
    assert!(bad.is_empty(), "IconUri must name the small PNG, never an exe (Windows' notification host keeps two copies of the whole file per notification):\n{}", bad.join("\n"));
}
