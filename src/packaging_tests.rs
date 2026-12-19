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

/// Whether an Inno entry's `Flags:` holds `flag` (Inno reads flags case-insensitively).
fn iss_has_flag(line: &str, flag: &str) -> bool {
    iss_param(line, "Flags").is_some_and(|f| f.split_whitespace().any(|t| t.eq_ignore_ascii_case(flag)))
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
    // and it decodes, to that size
    let mut reader = png::Decoder::new(std::io::Cursor::new(&bytes)).read_info().unwrap_or_else(|e| panic!("{} does not decode: {e}", path.display()));
    let mut pixels = vec![0; reader.output_buffer_size().expect("frame size fits in memory")];
    let frame = reader.next_frame(&mut pixels).unwrap_or_else(|e| panic!("{} does not decode: {e}", path.display()));
    assert_eq!((frame.width, frame.height), (w, h));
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
    for f in ["uninsneveruninstall", "onlyifdoesntexist", "dontcopy", "skipifsourcedoesntexist"] { assert!(!iss_has_flag(icon, f), "the icon entry has {f}"); }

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
    for f in ["createvalueifdoesntexist", "dontcreatekey", "uninsneveruninstall"] {
        assert!(!iss_has_flag(icon_uri, f), "IconUri has {f}: an update must overwrite an exe value an older install left");
    }
    let display: Vec<_> = reg.iter().filter(key).filter(|l| iss_param(l, "ValueName") == Some("DisplayName")).collect();
    assert_eq!(display.len(), 1);
    assert!(iss_has_flag(display[0], "uninsdeletekey"), "the uninstaller deletes the app id key");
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

/// The files the guard reads: hidden folders (other worktrees under .claude, .git, tool caches)
/// are left out except .github, as are build output and links.
fn repo_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_symlink() { continue; }
        let name = e.file_name().to_string_lossy().to_string();
        if kind.is_dir() {
            if (name.starts_with('.') && name != ".github") || matches!(name.as_str(), "target" | "node_modules" | "dist") { continue; }
            repo_files(&e.path(), out);
        } else if kind.is_file() {
            out.push(e.path());
        }
    }
}

fn names_exe(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    [".exe", "appexe", "exesource", "current_exe"].iter().any(|x| l.contains(x))
}

/// The places in one file (by its name) where IconUri is given an exe, as "line: text". Prose
/// (Markdown, text) is not read. Rust code may not mention IconUri at all: the installers own
/// the registration, and a value the app built (`current_exe()`) would not show in the line. In
/// the Inno script each entry, or [Code] statement, naming IconUri is read with its #define
/// values filled in; in WiX the element; in scripts and workflows the lines around it.
fn exe_icon_uris(name: &str, text: &str) -> Vec<String> {
    let ext = name.rsplit_once('.').map(|(_, x)| x.to_ascii_lowercase()).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let hits = || lines.iter().enumerate().filter(|(_, l)| l.to_ascii_lowercase().contains("iconuri")).map(|(n, _)| n);
    let report = |n: usize| format!("{}: {}", n + 1, lines[n].trim());
    match ext.as_str() {
        "rs" => hits().map(report).collect(),
        "iss" | "isi" => {
            let defines: Vec<(String, String)> = lines.iter().filter_map(|l| {
                let rest = l.trim_start().strip_prefix("#define ")?;
                let (k, v) = rest.trim().split_once(char::is_whitespace)?;
                Some((format!("{{#{k}}}"), v.trim().trim_matches('"').to_string()))
            }).collect();
            let expand = |s: &str| {
                let mut s = s.to_string();
                for _ in 0..4 { for (k, v) in &defines { s = s.replace(k.as_str(), v); } }
                s
            };
            let code_from = lines.iter().position(|l| l.trim().eq_ignore_ascii_case("[Code]")).unwrap_or(usize::MAX);
            hits().filter(|&n| {
                let t = lines[n].trim_start();
                if t.starts_with(';') || t.starts_with("//") { return false; }
                let mut entry = lines[n].to_string();
                if n > code_from {
                    // a Pascal statement runs to its semicolon
                    let mut m = n;
                    while !lines[m].trim_end().ends_with(';') && m + 1 < lines.len() && m < n + 5 { m += 1; entry.push_str(lines[m]); }
                }
                names_exe(&expand(&entry))
            }).map(report).collect()
        }
        "wxs" | "wxi" | "xml" => {
            let mut bad = vec![];
            let mut at = 0;
            let lower = text.to_ascii_lowercase();
            while let Some(i) = lower[at..].find("iconuri").map(|i| i + at) {
                at = i + 1;
                let before = &text[..i];
                if before.rfind("<!--") > before.rfind("-->") { continue; }
                let from = before.rfind('<').unwrap_or(0);
                let to = text[i..].find('>').map_or(text.len(), |j| i + j);
                if names_exe(&text[from..to]) { bad.push(report(before.matches('\n').count())); }
            }
            bad
        }
        "ps1" | "psm1" | "psd1" | "yml" | "yaml" | "sh" | "bash" | "bat" | "cmd" | "reg" | "py" | "toml" | "json" | "js" | "ts" | "cs" | "nsi" => {
            hits().filter(|&n| names_exe(&lines[n.saturating_sub(3)..(n + 4).min(lines.len())].join("\n"))).map(report).collect()
        }
        _ => vec![],
    }
}

#[test]
fn the_guard_finds_an_exe_icon_and_lets_prose_be() {
    let iss = "#define AppExe \"mdmail.exe\"\n#define Png \"n.png\"\n#define Alias \"{#AppExe}\"\n[Registry]\n; never set IconUri to mdmail.exe\n\
        Root: HKCU; ValueName: \"IconUri\"; ValueData: \"{app}\\{#Png}\"\n\
        Root: HKCU; ValueName: \"IconUri\"; ValueData: \"{app}\\{#Alias}\"\n\
        [Code]\nRegWriteStringValue(HKCU, 'Software\\Classes\\AppUserModelId\\mdmail.Mail', 'IconUri',\n  ExpandConstant('{app}\\mdmail.exe'));\n";
    assert_eq!(exe_icon_uris("mdmail.iss", iss).len(), 2, "the aliased exe and the [Code] statement: {:?}", exe_icon_uris("mdmail.iss", iss));
    let wxs = "<!-- IconUri was mdmail.exe -->\n<RegistryValue Name=\"IconUri\" Type=\"string\" Value=\"[APPLICATIONFOLDER]notification-icon.png\" />\n<RegistryValue Name=\"IconUri\"\n  Value=\"[APPLICATIONFOLDER]mdmail.exe\" />\n";
    assert_eq!(exe_icon_uris("main.wxs", wxs), vec!["3: <RegistryValue Name=\"IconUri\"".to_string()]);
    assert_eq!(exe_icon_uris("r.ps1", "$exe = Join-Path $dir 'mdmail.exe'\nSet-ItemProperty $key -Name IconUri -Value $exe\n").len(), 1);
    assert_eq!(exe_icon_uris("r.ps1", "Set-ItemProperty $key -Name IconUri -Value $png\n").len(), 0);
    assert_eq!(exe_icon_uris("win.rs", "set(\"IconUri\", &std::env::current_exe()?)").len(), 1);
    assert_eq!(exe_icon_uris("NOTES.md", "never set IconUri to mdmail.exe").len(), 0);
}

#[test]
fn nothing_registers_an_exe_as_the_notification_icon() {
    let this = root().join("src").join("packaging_tests.rs");
    let mut files = vec![];
    repo_files(root(), &mut files);
    assert!(files.iter().any(|p| p.ends_with("mdmail.iss")) && files.iter().any(|p| p.ends_with("main.wxs")), "the walk reaches the installers");
    for p in &files {
        let folders = p.strip_prefix(root()).unwrap().parent().into_iter().flat_map(|f| f.components());
        for c in folders {
            let c = c.as_os_str().to_string_lossy();
            assert!(!c.starts_with('.') || c == ".github", "the walk read {} in a hidden folder", p.display());
        }
    }
    let mut bad = vec![];
    for path in files.iter().filter(|p| **p != this) {
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        let name = path.file_name().unwrap().to_string_lossy();
        for hit in exe_icon_uris(&name, &text) { bad.push(format!("{}:{hit}", path.strip_prefix(root()).unwrap_or(path).display())); }
    }
    assert!(bad.is_empty(), "IconUri must name the small PNG, never an exe, and only the installers write it (Windows' notification host keeps two copies of the whole file per notification):\n{}", bad.join("\n"));
}
