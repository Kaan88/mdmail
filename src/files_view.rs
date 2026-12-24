//! Files depth, part 2 (G-013..015): how the folder is shown and looked into.
//!
//! * Settings > Files (S-keyless-054..060): Bulwark keeps one synced object `filesSettings`
//!   (lib/files-settings.ts); the keyless schema rows edit its fields as `files:<field>`.
//! * The listing (Bulwark file-browser.tsx displayResources): hidden dot-files left out unless
//!   shown, a search of the folder (not of its subfolders), folders first in both directions,
//!   then name (natural, case and accents ignored), size or date, ties by name. The column heads
//!   change the order for the session (handleSort); a new default applies at once.
//! * File-type icons and image thumbnails (file-views.tsx, file-item-parts.tsx): a thumbnail is
//!   fetched and scaled down, and kept in a bounded cache keyed by blob id (blobs never change).
//! * The details panel's rows (file-details-panel.tsx) and the preview of images, text and .eml
//!   (file-preview-modal.tsx, image-preview-modal.tsx, eml-preview.tsx). PDF, audio and video
//!   use the system handler when needed. The server parses an .eml (Email/parse) and its body,
//!   like an HTML file, is sanitised like a message's into a page for a web view (the reader's
//!   CSP with nothing remote and no scripts), or shown as its text.
use crate::jmap::Client;
use crate::ui_types::{Color, Raster};
use serde_json::{json, Map, Value};
use std::cmp::Ordering;
use std::collections::HashMap;

// ---------------------------------------------------------------- settings (pure)

/// The synced settings key (Bulwark settings-store `filesSettings`).
pub const SETTINGS_KEY: &str = "filesSettings";
/// The details panel stays open on this device (Bulwark localStorage `files-show-details`).
pub const DETAILS_KEY: &str = "filesShowDetails";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey { Name, Size, Modified }

impl SortKey {
    pub fn as_str(self) -> &'static str { match self { SortKey::Name => "name", SortKey::Size => "size", SortKey::Modified => "modified" } }
    pub fn parse(s: &str) -> Option<SortKey> { match s { "name" => Some(SortKey::Name), "size" => Some(SortKey::Size), "modified" => Some(SortKey::Modified), _ => None } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir { Asc, Desc }

impl Dir {
    pub fn as_str(self) -> &'static str { if self == Dir::Asc { "asc" } else { "desc" } }
}

/// Bulwark FilesSettings.
#[derive(Clone, Debug, PartialEq)]
pub struct FilesSettings {
    pub grid: bool,
    pub show_icons: bool,
    pub colored_icons: bool,
    pub sort_key: SortKey,
    pub sort_dir: Dir,
    pub show_hidden: bool,
    pub show_thumbnails: bool,
}

/// Bulwark DEFAULT_FILES_SETTINGS.
impl Default for FilesSettings {
    fn default() -> Self {
        FilesSettings { grid: false, show_icons: true, colored_icons: true, sort_key: SortKey::Name, sort_dir: Dir::Asc, show_hidden: false, show_thumbnails: true }
    }
}

/// The values each field may take (Bulwark CHOICES).
fn choices(field: &str) -> Option<Vec<Value>> {
    Some(match field {
        "defaultViewMode" => vec![json!("list"), json!("grid")],
        "defaultSortKey" => vec![json!("name"), json!("size"), json!("modified")],
        "defaultSortDir" => vec![json!("asc"), json!("desc")],
        "showIcons" | "coloredIcons" | "showHiddenFiles" | "showThumbnails" => vec![json!(true), json!(false)],
        _ => return None,
    })
}

const FIELDS: [&str; 7] = ["defaultViewMode", "showIcons", "coloredIcons", "defaultSortKey", "defaultSortDir", "showHiddenFiles", "showThumbnails"];

impl FilesSettings {
    /// Bulwark normalizeFilesSettings: known keys with valid values, the rest default.
    pub fn normalize(v: Option<&Value>) -> FilesSettings {
        let mut out = FilesSettings::default();
        let Some(o) = v.and_then(|v| v.as_object()) else { return out };
        for f in FIELDS {
            let Some(x) = o.get(f) else { continue };
            if !choices(f).is_some_and(|c| c.contains(x)) { continue; }
            out.apply(f, x);
        }
        out
    }

    fn apply(&mut self, field: &str, x: &Value) {
        let b = x.as_bool().unwrap_or(false);
        match field {
            "defaultViewMode" => self.grid = x == "grid",
            "showIcons" => self.show_icons = b,
            "coloredIcons" => self.colored_icons = b,
            "defaultSortKey" => self.sort_key = SortKey::parse(x.as_str().unwrap_or("")).unwrap_or(SortKey::Name),
            "defaultSortDir" => self.sort_dir = if x == "desc" { Dir::Desc } else { Dir::Asc },
            "showHiddenFiles" => self.show_hidden = b,
            "showThumbnails" => self.show_thumbnails = b,
            _ => {}
        }
    }

    pub fn field(&self, field: &str) -> Value {
        match field {
            "defaultViewMode" => json!(if self.grid { "grid" } else { "list" }),
            "showIcons" => json!(self.show_icons),
            "coloredIcons" => json!(self.colored_icons),
            "defaultSortKey" => json!(self.sort_key.as_str()),
            "defaultSortDir" => json!(self.sort_dir.as_str()),
            "showHiddenFiles" => json!(self.show_hidden),
            "showThumbnails" => json!(self.show_thumbnails),
            _ => Value::Null,
        }
    }

    pub fn to_json(&self) -> Value {
        Value::Object(FIELDS.iter().map(|f| (f.to_string(), self.field(f))).collect())
    }

    pub fn from_prefs(p: &Map<String, Value>) -> FilesSettings { FilesSettings::normalize(p.get(SETTINGS_KEY)) }
}

/// The settings as saved now.
pub fn settings() -> FilesSettings { FilesSettings::from_prefs(&crate::settings::snapshot()) }

/// Settings > Files rows, keyless in the extracted schema (S-keyless-054..060), by label.
pub fn row_key(label: &str) -> Option<&'static str> {
    Some(match label {
        "Show files as" => "files:defaultViewMode",
        "Default sort" => "files:defaultSortKey",
        "Sort direction" => "files:defaultSortDir",
        "Show file icons" => "files:showIcons",
        "Coloured icons" => "files:coloredIcons",
        "Show thumbnails" => "files:showThumbnails",
        "Show hidden files" => "files:showHiddenFiles",
        _ => return None,
    })
}

/// The options of the select rows among them (Bulwark settings-schema page files).
pub fn row_options(key: &str) -> Option<Vec<(Value, &'static str)>> {
    Some(match key {
        "files:defaultViewMode" => vec![(json!("list"), "List"), (json!("grid"), "Grid")],
        "files:defaultSortKey" => vec![(json!("name"), "Name"), (json!("size"), "Size"), (json!("modified"), "Modified")],
        "files:defaultSortDir" => vec![(json!("asc"), "Ascending"), (json!("desc"), "Descending")],
        _ => return None,
    })
}

/// The current value of a `files:<field>` row.
pub fn row_value(prefs: &Map<String, Value>, key: &str) -> Value {
    FilesSettings::from_prefs(prefs).field(key.strip_prefix("files:").unwrap_or(key))
}

/// Change one field of the object in `prefs` (the others are kept, normalised); a value Bulwark
/// would not take changes nothing. Returns whether it changed.
pub fn set_field(prefs: &mut Map<String, Value>, field: &str, v: &Value) -> bool {
    let field = field.strip_prefix("files:").unwrap_or(field);
    if !choices(field).is_some_and(|c| c.contains(v)) { return false; }
    let mut s = FilesSettings::from_prefs(prefs);
    s.apply(field, v);
    prefs.insert(SETTINGS_KEY.into(), s.to_json());
    true
}

// ---------------------------------------------------------------- listing (pure)

/// One listed item, as the order sees it.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
    /// ms since the epoch, 0 when unknown (Bulwark `new Date(x || 0)`)
    pub modified: i64,
    /// lower case without accents: the base letters localeCompare's `sensitivity: "base"` compares
    fold: String,
}

impl Entry {
    pub fn new(name: &str, dir: bool, size: u64, modified: i64) -> Entry {
        Entry { name: name.to_string(), dir, size, modified, fold: fold(name) }
    }
}

/// Lower case, accents dropped: "Été" -> "ete".
pub fn fold(s: &str) -> String {
    let lower = s.to_lowercase();
    if lower.is_ascii() { return lower; }
    let nfd = icu_normalizer::DecomposingNormalizerBorrowed::new_nfd().normalize(&lower).into_owned();
    nfd.chars().filter(|c| !is_mark(*c)).collect()
}

fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// Where a character sorts in a collation's primary order: spaces, then punctuation and
/// symbols, then digits, then letters (as ICU's root order does), then by code point.
fn weight(c: char) -> (u8, u32) {
    let class = if c.is_whitespace() { 0 } else if c.is_ascii_punctuation() || (!c.is_alphanumeric() && !c.is_ascii_digit()) { 1 } else if c.is_ascii_digit() { 2 } else { 3 };
    (class, c as u32)
}

/// localeCompare with `numeric: true`: runs of digits compare by their value ("2" < "10").
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(p), Some(q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let mut da = String::new();
                while let Some(c) = x.peek().copied().filter(|c| c.is_ascii_digit()) { da.push(c); x.next(); }
                let mut db = String::new();
                while let Some(c) = y.peek().copied().filter(|c| c.is_ascii_digit()) { db.push(c); y.next(); }
                let (ta, tb) = (da.trim_start_matches('0'), db.trim_start_matches('0'));
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if o != Ordering::Equal { return o; }
            }
            (Some(p), Some(q)) => {
                let o = weight(p).cmp(&weight(q));
                if o != Ordering::Equal { return o; }
                x.next();
                y.next();
            }
        }
    }
}

/// The tie-break, localeCompare without options: base letters, then accents, then case (lower
/// case first), then the code points.
pub fn tie(a: &Entry, b: &Entry) -> Ordering {
    a.fold.cmp(&b.fold)
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| {
            // lower case before upper case at the first place they differ
            for (p, q) in a.name.chars().zip(b.name.chars()) {
                if p != q && p.to_lowercase().eq(q.to_lowercase()) { return if p.is_lowercase() { Ordering::Less } else { Ordering::Greater }; }
            }
            Ordering::Equal
        })
        .then_with(|| a.name.cmp(&b.name))
}

/// Bulwark's comparator: folders always first, then the key, then the name; the direction
/// turns the key and the tie-break round, never the folders.
pub fn compare(a: &Entry, b: &Entry, key: SortKey, dir: Dir) -> Ordering {
    if a.dir != b.dir { return if a.dir { Ordering::Less } else { Ordering::Greater }; }
    let mut c = match key {
        SortKey::Name => natural(&a.fold, &b.fold),
        SortKey::Size => a.size.cmp(&b.size),
        SortKey::Modified => a.modified.cmp(&b.modified),
    };
    if c == Ordering::Equal { c = tie(a, b); }
    if dir == Dir::Desc { c.reverse() } else { c }
}

/// A dot-file or dot-folder (Bulwark `name.startsWith(".")`).
pub fn is_hidden(name: &str) -> bool { name.starts_with('.') }

/// Bulwark's search: the name holds the query, ignoring case.
pub fn matches(name: &str, query: &str) -> bool {
    query.is_empty() || name.to_lowercase().contains(&query.to_lowercase())
}

/// The order of the listed items: indices into `items`, filtered and sorted.
pub fn arrange(items: &[Entry], show_hidden: bool, query: &str, key: SortKey, dir: Dir) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..items.len()).filter(|&i| (show_hidden || !is_hidden(&items[i].name)) && matches(&items[i].name, query)).collect();
    idx.sort_by(|&i, &j| compare(&items[i], &items[j], key, dir));
    idx
}

/// A click on a column head (Bulwark handleSort): the same column turns round, another one
/// starts ascending for the name and descending for size and date.
pub fn sort_click(cur: (SortKey, Dir), clicked: SortKey) -> (SortKey, Dir) {
    if cur.0 == clicked { (clicked, if cur.1 == Dir::Asc { Dir::Desc } else { Dir::Asc }) }
    else { (clicked, if clicked == SortKey::Name { Dir::Asc } else { Dir::Desc }) }
}

/// A node's ISO date in ms (0 when missing or unreadable).
pub fn iso_ms(v: &Value) -> i64 {
    v.as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|t| t.timestamp_millis()).unwrap_or(0)
}

/// The previous and next file of the listing (Bulwark previewNeighbours).
pub fn neighbours(order: &[String], cur: &str) -> (Option<String>, Option<String>) {
    let Some(i) = order.iter().position(|k| k == cur) else { return (None, None) };
    (i.checked_sub(1).map(|j| order[j].clone()), order.get(i + 1).cloned())
}

// ---------------------------------------------------------------- icons (pure)

/// The extension, lower case ("" without one; ".bashrc" has none).
fn ext_of(name: &str) -> String {
    match name.rsplit_once('.') { Some((stem, e)) if !stem.is_empty() => e.to_lowercase(), _ => String::new() }
}

const IMAGE_EXT: &[&str] = &["jpg", "jpeg", "png", "gif", "svg", "webp", "bmp", "ico", "avif", "tif", "tiff"];
const TEXT_ICON_EXT: &[&str] = &["txt", "md", "markdown", "json", "xml", "html", "htm", "css", "js", "ts", "jsx", "tsx", "py", "rb", "java", "c", "cpp", "h", "hpp", "go", "rs",
    "sh", "bash", "zsh", "yaml", "yml", "toml", "ini", "cfg", "conf", "env", "log", "csv", "sql", "graphql", "vue", "svelte", "astro", "php", "pl", "swift", "kt", "scala", "r", "lua", "vim"];

/// Bulwark isImageFile (file-icons.tsx).
pub fn is_image_name(name: &str) -> bool { IMAGE_EXT.contains(&ext_of(name).as_str()) }

/// Icon kind and its colour (Bulwark fileIconFor, the same order and Tailwind colours).
pub fn icon_kind(name: &str) -> (&'static str, (u8, u8, u8)) {
    let e = ext_of(name);
    let e = e.as_str();
    let base = name.to_lowercase();
    let has = |l: &[&str]| l.contains(&e);
    if has(&["svg", "ai", "eps", "ps", "sketch", "fig", "xd", "gvdesign"]) { return ("vector", (0xf9, 0x73, 0x16)); }
    if has(&["obj", "fbx", "gltf", "glb", "stl", "3mf", "step", "stp", "iges", "igs", "blend", "3ds", "dae", "usdz", "usd", "usda", "usdc", "ply", "wrl", "c4d", "max", "ma", "mb", "dwg", "dxf"]) { return ("3d", (0x06, 0xb6, 0xd4)); }
    if has(IMAGE_EXT) { return ("image", (0x10, 0xb9, 0x81)); }
    if has(&["mp3", "wav", "ogg", "flac", "aac", "m4a", "wma", "opus"]) { return ("audio", (0xa8, 0x55, 0xf7)); }
    if has(&["mp4", "webm", "ogv", "mov", "avi", "mkv", "m4v"]) { return ("video", (0xec, 0x48, 0x99)); }
    if has(&["zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zst", "lz", "lzma", "tgz", "tbz2", "txz", "cab", "iso", "img"]) { return ("archive", (0xd9, 0x77, 0x06)); }
    if has(&["exe", "msi", "dmg", "app", "appimage", "deb", "rpm", "snap", "flatpak", "bat", "cmd", "com", "scr", "ps1", "apk", "ipa", "jar", "run"]) { return ("exec", (0xef, 0x44, 0x44)); }
    if has(&["xls", "xlsx", "ods", "numbers", "tsv"]) { return ("sheet", (0x16, 0xa3, 0x4a)); }
    if has(&["ppt", "pptx", "odp", "key"]) { return ("slides", (0xea, 0x58, 0x0c)); }
    if has(&["doc", "docx", "odt", "rtf"]) { return ("doc", (0x25, 0x63, 0xeb)); }
    if has(&["ttf", "otf", "woff", "woff2", "eot"]) { return ("font", (0x63, 0x66, 0xf1)); }
    if has(&["db", "sqlite", "sqlite3", "mdb", "accdb"]) { return ("db", (0x64, 0x74, 0x8b)); }
    if e == "pdf" { return ("pdf", (0xdc, 0x26, 0x26)); }
    if has(TEXT_ICON_EXT) || ["dockerfile", "makefile", "readme", "license", "changelog"].contains(&base.as_str()) { return ("code", (0xca, 0x8a, 0x04)); }
    ("file", (0, 0, 0))
}

/// The stroke path (24 x 24) drawn for an icon kind.
pub fn icon_path(kind: &str) -> &'static str {
    match kind {
        "folder" => "M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z",
        "image" => "M3 3h18v18H3z M8.5 10a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3z M21 15l-5-5L5 21",
        "vector" => "M12 19l7-7 3 3-7 7-3-3z M18 13l-1.5-7.5L2 2l3.5 14.5L13 18l5-5z M2 2l7.586 7.586 M11 13a2 2 0 1 0 0-4 2 2 0 0 0 0 4z",
        "3d" => "M21 16V8l-9-5-9 5v8l9 5 9-5z M3.27 6.96L12 12.01l8.73-5.05 M12 22.08V12",
        "audio" => "M9 18V5l12-2v13 M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0z M21 16a3 3 0 1 1-6 0 3 3 0 0 1 6 0z",
        "video" => "M23 7l-7 5 7 5V7z M1 5h15v14H1z",
        "archive" => "M21 8v13H3V8 M1 3h22v5H1z M10 12h4",
        "exec" => "M4 17l6-6-6-6 M12 19h8",
        "sheet" => "M3 3h18v18H3z M3 9h18 M3 15h18 M9 3v18",
        "slides" => "M2 3h20v13H2z M12 16v5 M8 21h8",
        "doc" | "pdf" => "M14 2H6v20h12V8z M14 2v6h6 M8 13h8 M8 17h8 M8 9h2",
        "font" => "M4 7V4h16v3 M9 20h6 M12 4v16",
        "db" => "M12 8c4.97 0 9-1.34 9-3s-4.03-3-9-3-9 1.34-9 3 4.03 3 9 3z M21 12c0 1.66-4 3-9 3s-9-1.34-9-3 M3 5v14c0 1.66 4 3 9 3s9-1.34 9-3V5",
        "code" => "M16 18l6-6-6-6 M8 6l-6 6 6 6",
        _ => "M14 2H6v20h12V8z M14 2v6h6",
    }
}

// ---------------------------------------------------------------- preview kinds and caps (pure)

/// Bulwark FilePreviewKind (lib/file-preview.ts); SVG is split from the raster images: Bulwark
/// shows it in an <img>, mdmail opens it in another app (see [`plan`]). mdmail adds three kinds
/// drawn by the toolkit's own Markdown page: a CSV or TSV file as a table, a .vcf file's
/// contacts (read by `vcard`) and an .ics file's events (read by the server, CalendarEvent/parse).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Image, Svg, Html, Eml, Pdf, Audio, Video, Markdown, Csv, Contacts, Calendar, Text, Unsupported }

const PREVIEW_IMAGE_EXT: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "svg", "avif", "bmp", "ico", "tif", "tiff"];
const AUDIO_EXT: &[&str] = &["mp3", "wav", "ogg", "m4a", "flac", "aac", "opus"];
const VIDEO_EXT: &[&str] = &["mp4", "webm", "ogv", "mov", "m4v", "avi", "mkv"];
const TEXT_EXT: &[&str] = &["txt", "text", "log", "csv", "json", "xml", "css", "js", "mjs", "cjs", "ts", "tsx", "jsx",
    "yaml", "yml", "toml", "ini", "cfg", "conf", "env", "sql", "graphql", "html", "htm", "md", "markdown",
    // source code and other plain text, shown as text (never run)
    "rs", "py", "rb", "go", "java", "kt", "kts", "c", "h", "cc", "cpp", "hpp", "cs", "swift", "php", "pl", "lua", "r",
    "scala", "dart", "vue", "svelte", "scss", "sass", "less", "sh", "bash", "zsh", "ps1", "psm1", "bat", "cmd",
    "diff", "patch", "srt", "vtt", "properties", "gradle", "rst", "adoc", "tex", "bib", "nfo", "jsonl", "ndjson"];
const CSV_MIME: &[&str] = &["text/csv", "text/comma-separated-values", "text/tab-separated-values", "application/csv"];
const CONTACTS_MIME: &[&str] = &["text/vcard", "text/x-vcard", "text/directory"];
const TEXT_MIME: &[&str] = &["application/json", "application/ld+json", "application/xml", "application/javascript", "application/x-javascript", "application/typescript"];
/// The raster formats the `image` crate here decodes.
const DECODABLE: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "bmp", "ico", "tif", "tiff"];
const DECODABLE_MIME: &[&str] = &["image/png", "image/jpeg", "image/jpg", "image/pjpeg", "image/gif", "image/webp", "image/bmp", "image/x-icon", "image/vnd.microsoft.icon", "image/tiff"];

fn essence(mime: &str) -> String { mime.split(';').next().unwrap_or("").trim().to_lowercase() }

/// Bulwark getFilePreviewKind, by type first, then by extension.
pub fn preview_kind(name: &str, mime: &str) -> Kind {
    let (e, m) = (ext_of(name), essence(mime));
    let (e, m) = (e.as_str(), m.as_str());
    if m == "image/svg+xml" || e == "svg" { return Kind::Svg; }
    if m.starts_with("image/") || PREVIEW_IMAGE_EXT.contains(&e) { return Kind::Image; }
    if m == "text/html" || m == "application/xhtml+xml" || e == "html" || e == "htm" { return Kind::Html; }
    if m == "message/rfc822" || e == "eml" { return Kind::Eml; }
    if m == "application/pdf" || e == "pdf" { return Kind::Pdf; }
    if m.starts_with("audio/") || AUDIO_EXT.contains(&e) { return Kind::Audio; }
    if m.starts_with("video/") || VIDEO_EXT.contains(&e) { return Kind::Video; }
    if e == "md" || e == "markdown" { return Kind::Markdown; }
    if CSV_MIME.contains(&m) || e == "csv" || e == "tsv" { return Kind::Csv; }
    if CONTACTS_MIME.contains(&m) || e == "vcf" || e == "vcard" { return Kind::Contacts; }
    if m == "text/calendar" || e == "ics" || e == "ical" || e == "ifb" { return Kind::Calendar; }
    if m.starts_with("text/") || TEXT_MIME.contains(&m) || TEXT_EXT.contains(&e) { return Kind::Text; }
    Kind::Unsupported
}

/// The largest file of each kind the preview loads (bigger ones say so, with Open and Download).
pub const MAX_IMAGE_BYTES: u64 = 50 * 1024 * 1024;
pub const MAX_TEXT_BYTES: u64 = 20 * 1024 * 1024;
pub const MAX_HTML_BYTES: u64 = 5 * 1024 * 1024;
pub const MAX_EML_BYTES: u64 = 50 * 1024 * 1024;
/// A .vcf file is read whole (contacts may carry photos); bigger ones open elsewhere.
pub const MAX_CARD_BYTES: u64 = 5 * 1024 * 1024;
/// The text shown of a text file; the rest is left to Download.
pub const TEXT_SHOW_BYTES: usize = 256 * 1024;
/// A picture is refused above this many pixels, read from its header before it is decoded.
pub const MAX_PIXELS: u64 = 50_000_000;
/// The preview's longest edge in pixels (it is drawn to fit the window).
pub const SHOW_EDGE: u32 = 3840;
/// Thumbnails are at most this big (Bulwark skips images over 15 MB, MAX_THUMBNAIL_BYTES).
pub const MAX_THUMB_BYTES: u64 = 15 * 1024 * 1024;
pub const THUMB_EDGE: u32 = 192;

/// What opening a file does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// shown in the app: the kind and whether it is within its cap
    Preview(Kind, bool),
    /// Audio, video and unsupported formats open in their default app.
    External(Kind),
}

pub fn plan(name: &str, mime: &str, size: u64) -> Plan {
    let k = preview_kind(name, mime);
    let cap = match k {
        Kind::Image => {
            let (e, m) = (ext_of(name), essence(mime));
            if !(DECODABLE.contains(&e.as_str()) || DECODABLE_MIME.contains(&m.as_str())) { return Plan::External(k); }
            MAX_IMAGE_BYTES
        }
        // Not drawn in the app: an SVG is a program for the renderer (patterns, filters, markers,
        // style rules) and every in-process limit tried could still be exhausted by a crafted
        // file. Previewing it would need a sandboxed child process (a job object with a memory
        // cap, killed after a wall-clock limit), which is not built; it opens like a PDF.
        Kind::Svg => return Plan::External(k),
        Kind::Text | Kind::Markdown | Kind::Csv | Kind::Calendar => MAX_TEXT_BYTES,
        Kind::Contacts => MAX_CARD_BYTES,
        Kind::Html => MAX_HTML_BYTES,
        Kind::Eml => MAX_EML_BYTES,
        Kind::Pdf => MAX_IMAGE_BYTES,
        Kind::Audio | Kind::Video | Kind::Unsupported => return Plan::External(k),
    };
    Plan::Preview(k, size <= cap)
}

/// Bulwark canShowThumbnail: an image file with a blob, within the thumbnail cap. SVGs keep
/// their icon (mdmail never draws an SVG, see [`plan`]).
pub fn can_thumb(name: &str, mime: &str, size: u64, has_blob: bool, on: bool) -> bool {
    on && has_blob && is_image_name(name) && size <= MAX_THUMB_BYTES && matches!(plan(name, mime, size), Plan::Preview(Kind::Image, true))
}

// ---------------------------------------------------------------- decoding (pure)

/// Decode a text part or a legacy TNEF string. A BOM takes precedence over
/// the declared charset. Guess only when the input isn't already UTF-8.
pub(crate) fn decoded_bytes(bytes: &[u8], declared: Option<&str>, cut: bool) -> String {
    use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
    use mail_parser::decoders::charsets::Charset;
    let (bytes, charset) = if let Some(b) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        (b, Some(Charset::Utf8))
    } else if let Some(b) = bytes.strip_prefix(&[0xff, 0xfe]) {
        (b, Some(Charset::Utf16Le))
    } else if let Some(b) = bytes.strip_prefix(&[0xfe, 0xff]) {
        (b, Some(Charset::Utf16Be))
    } else {
        (bytes, declared.and_then(|s| Charset::from_label(s.as_bytes())))
    };
    if matches!(charset, None | Some(Charset::Utf8)) {
        match std::str::from_utf8(bytes) {
            Ok(text) => return text.to_owned(),
            Err(e) if cut && e.error_len().is_none() => {
                return String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned();
            }
            _ => {}
        }
    }
    // Reaching this point with a UTF-8 label means validation failed.
    let charset = charset.filter(|c| !matches!(c, Charset::Utf8)).unwrap_or_else(|| {
        let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
        detector.feed(bytes, true);
        let encoding = detector.guess(None, Utf8Detection::Deny);
        Charset::from_label(encoding.name().as_bytes()).unwrap_or(Charset::Windows1252)
    });
    charset.decode(bytes).into_owned()
}

/// The charset a type names, lower case.
fn charset(mime: &str) -> Option<String> {
    mime.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        (k.trim().eq_ignore_ascii_case("charset")).then(|| v.trim().trim_matches('"').to_lowercase())
    })
}

/// A text file's text, at most `cap` bytes of it: a byte order mark first, then the type's
/// charset, then UTF-8 or a detected legacy encoding. Line ends become `\n`;
/// control characters other than tab and line ends are shown as U+FFFD. Returns the text and
/// whether it was cut.
pub fn decode_text(bytes: &[u8], mime: &str, cap: usize) -> (String, bool) {
    let cut = bytes.len() > cap;
    let b = &bytes[..bytes.len().min(cap)];
    let text = decoded_bytes(b, charset(mime).as_deref(), cut);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => { if chars.peek() == Some(&'\n') { chars.next(); } out.push('\n'); }
            '\n' | '\t' => out.push(c),
            c if c.is_control() => out.push('\u{FFFD}'),
            c => out.push(c),
        }
    }
    (out, cut)
}

/// Decode a raster image within the limits and scale it to fit `edge` (never up).
pub fn decode_image(bytes: &[u8], edge: u32) -> Result<Raster, String> {
    let open = || image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string());
    let reader = open()?;
    let icon = reader.format() == Some(image::ImageFormat::Ico);
    let (w, h) = reader.into_dimensions().map_err(|e| e.to_string())?;
    if w == 0 || h == 0 { return Err("The picture is empty.".into()); }
    if (icon && (w > 256 || h > 256)) || (w as u64) * (h as u64) > MAX_PIXELS { return Err("The picture is too large to preview.".into()); }
    let mut lim = image::Limits::default();
    lim.max_image_width = Some(w);
    lim.max_image_height = Some(h);
    lim.max_alloc = Some(256 * 1024 * 1024);
    let img = crate::picture::decode(bytes, lim).map_err(|e| e.to_string())?;
    let img = if w > edge || h > edge { img.thumbnail(edge, edge) } else { img };
    let t = img.into_rgba8();
    Ok(Raster::new(t))
}

/// A thumbnail of an image file's bytes.
pub fn thumbnail(name: &str, mime: &str, bytes: &[u8]) -> Option<Raster> {
    if preview_kind(name, mime) != Kind::Image { return None; }
    decode_image(bytes, THUMB_EDGE).ok()
}

// ---------------------------------------------------------------- thumbnail cache (pure)

/// A cache bounded by entry count and bytes; the least recently used entry goes first.
pub struct Lru<V> {
    max_items: usize,
    max_bytes: usize,
    bytes: usize,
    tick: u64,
    map: HashMap<String, (u64, usize, V)>,
}

impl<V: Clone> Lru<V> {
    pub fn new(max_items: usize, max_bytes: usize) -> Self { Lru { max_items, max_bytes, bytes: 0, tick: 0, map: HashMap::new() } }
    #[cfg(test)]
    pub fn len(&self) -> usize { self.map.len() }
    #[cfg(test)]
    pub fn bytes(&self) -> usize { self.bytes }
    pub fn contains(&self, k: &str) -> bool { self.map.contains_key(k) }
    pub fn get(&mut self, k: &str) -> Option<V> {
        self.tick += 1;
        let t = self.tick;
        self.map.get_mut(k).map(|e| { e.0 = t; e.2.clone() })
    }
    pub fn insert(&mut self, k: String, v: V, size: usize) {
        if size > self.max_bytes { return; }
        self.tick += 1;
        if let Some(old) = self.map.insert(k, (self.tick, size, v)) { self.bytes -= old.1; }
        self.bytes += size;
        while self.map.len() > self.max_items || self.bytes > self.max_bytes {
            let Some(oldest) = self.map.iter().min_by_key(|e| e.1 .0).map(|e| e.0.clone()) else { break };
            if let Some(e) = self.map.remove(&oldest) { self.bytes -= e.1; }
        }
    }
}

pub const THUMB_ITEMS: usize = 400;
pub const THUMB_BYTES: usize = 48 * 1024 * 1024;

// ---------------------------------------------------------------- details (pure)

/// Bulwark kindOf: "Folder", "PDF file", else the type or "File".
pub fn kind_of(name: &str, dir: bool, mime: &str) -> String {
    if dir { return "Folder".into(); }
    let e = ext_of(name);
    if !e.is_empty() { return format!("{} file", e.to_uppercase()); }
    if mime.is_empty() { "File".into() } else { mime.into() }
}

/// The Type row: the file's type, else its kind.
pub fn type_row(name: &str, dir: bool, mime: &str) -> String {
    if dir || mime.is_empty() { kind_of(name, dir, mime) } else { mime.into() }
}

/// "No folders, no files", "1 folder, 3 files" (Bulwark folder_summary).
pub fn folder_summary(folders: usize, files: usize) -> String {
    let f = match folders { 0 => "No folders".to_string(), 1 => "1 folder".into(), n => format!("{n} folders") };
    let g = match files { 0 => "no files".to_string(), 1 => "1 file".into(), n => format!("{n} files") };
    format!("{f}, {g}")
}

/// A path from the root names: "/" for the root, "/Documents/report.pdf".
pub fn path_of(names: &[String]) -> String {
    if names.is_empty() { "/".into() } else { format!("/{}", names.join("/")) }
}

/// A full date and time for the panel (Bulwark formatFullDate), in the list's style.
pub fn full_date(t: chrono::DateTime<chrono::Local>, fmt: crate::cal_fmt::DateFmt) -> String {
    fmt.stamp(t.naive_local(), true, false)
}

// ---------------------------------------------------------------- listed nodes

/// A node as an order entry; in the trash the date is when it was deleted.
pub fn entry(n: &Value, deleted_ms: Option<i64>) -> Entry {
    let dir = crate::files::is_dir(n);
    Entry::new(n["name"].as_str().unwrap_or(""), dir, if dir { 0 } else { n["size"].as_u64().unwrap_or(0) }, deleted_ms.unwrap_or_else(|| iso_ms(&n["modified"])))
}

/// A listed node's icon: the stroke path, whether it is a typed icon (not the plain file or
/// folder) and its tint.
pub fn node_icon(n: &Value) -> (&'static str, bool, Color) {
    let dir = crate::files::is_dir(n);
    let (kind, (r, g, b)) = if dir { ("folder", (0, 0, 0)) } else { icon_kind(n["name"].as_str().unwrap_or("")) };
    (icon_path(kind), kind != "file" && kind != "folder", Color::from_rgb_u8(r, g, b))
}

/// Whether a listed node gets a thumbnail (an image file with a blob, within the cap, the
/// setting on).
pub fn node_can_thumb(n: &Value, fs: &FilesSettings) -> bool {
    let blob = n["blobId"].as_str().unwrap_or("");
    !crate::files::is_dir(n) && can_thumb(n["name"].as_str().unwrap_or(""), &crate::files::mime(n), n["size"].as_u64().unwrap_or(0), !blob.is_empty(), fs.show_thumbnails)
}

// ---------------------------------------------------------------- thumbnails (fetch)

/// Fetch and scale down an image file's thumbnail (blocking). `Err(true)`: the file is not a
/// picture that can be drawn (not worth asking for again); `Err(false)`: the download failed.
pub fn fetch_thumb(c: &Client, acc: &str, blob: &str, name: &str, mime: &str) -> Result<Raster, bool> {
    match c.download_prefix(acc, blob, mime, MAX_THUMB_BYTES as usize) {
        Ok(b) if b.len() as u64 <= MAX_THUMB_BYTES => thumbnail(name, mime, &b).ok_or(true),
        Ok(_) => Err(true),
        Err(_) => Err(false),
    }
}

/// The bytes a thumbnail takes in the cache.
pub fn raster_bytes(r: &Raster) -> usize { (r.width() * r.height() * 4) as usize }

// ---------------------------------------------------------------- the details panel

/// The names from the root down to node `k`.
pub fn names_to(k: &str) -> Vec<String> {
    let mut names = vec![];
    let mut cur = k.to_string();
    let mut guard = 0;
    while !cur.is_empty() && guard < 64 {
        guard += 1;
        let Some(n) = crate::files::node(&cur) else { break };
        names.push(n["name"].as_str().unwrap_or("").to_string());
        cur = crate::files::parent_key(&n);
    }
    names.reverse();
    names
}

fn date_of(v: &Value, fmt: crate::cal_fmt::DateFmt) -> String {
    crate::mail::parse_time(v).map(|t| full_date(t, fmt)).unwrap_or_default()
}

/// The details panel's rows for one node (Bulwark file-details-panel.tsx).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub name: String,
    pub folder: bool,
    pub kind: String,
    pub typ: String,
    pub size: String,
    pub modified: String,
    pub created: String,
    pub path: String,
    pub can_preview: bool,
    pub can_star: bool,
    pub starred: bool,
}

/// The details for the selected node.
pub fn details(key: &str, n: &Value) -> Details {
    let fmt = crate::cal_fmt::DateFmt::current();
    let name = n["name"].as_str().unwrap_or("").to_string();
    let dir = crate::files::is_dir(n);
    let mime = if dir { String::new() } else { n["type"].as_str().or(n["mediaType"].as_str()).unwrap_or("").to_string() };
    let shared_in = n["_shared"] == true;
    let size = n["size"].as_u64().unwrap_or(0);
    Details {
        kind: kind_of(&name, dir, &mime),
        typ: type_row(&name, dir, &mime),
        size: if dir { String::new() } else { crate::human_size(size) },
        modified: date_of(&n["modified"], fmt),
        created: date_of(&n["created"], fmt),
        path: path_of(&names_to(key)),
        can_preview: !dir && matches!(plan(&name, &mime, size), Plan::Preview(..)),
        can_star: dir && !shared_in,
        starred: dir && crate::files::is_starred(key),
        folder: dir,
        name,
    }
}

// ---------------------------------------------------------------- the preview

/// What the preview shows once its load is done.
pub enum Shown {
    Image(Raster),
    Pdf(Vec<u8>),
    Text(String, bool),
    /// an .md file's text (drawn rendered by the toolkit's Markdown renderer; `cut` keeps the
    /// plain text view, which can say the file continues)
    Markdown(String, bool),
    /// an .eml's or HTML file's page (doc_page) and its body as it came (the text shown when
    /// there is no web view)
    Doc { page: String, body: String, head: Option<EmlHead>, cut: bool },
    Error(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmlHead { pub from: String, pub to: String, pub cc: String, pub date: String, pub subject: String, pub atts: String }

fn addr(a: &Value) -> String {
    let (n, e) = (a["name"].as_str().unwrap_or(""), a["email"].as_str().unwrap_or(""));
    if !n.is_empty() && !e.is_empty() { format!("{n} <{e}>") } else if !e.is_empty() { e.into() } else { n.into() }
}

fn addrs(v: &Value) -> String { no_bidi(&v.as_array().map(|l| l.iter().map(addr).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")).unwrap_or_default()) }

/// Without the direction controls a sender could use to make a name read backwards (Bulwark
/// eml-preview.tsx strips them from the header and the attachment names).
fn no_bidi(s: &str) -> String { s.chars().filter(|c| !crate::attachments::is_bidi_control(*c)).collect() }

/// An .eml's or HTML file's page for a web view: the body cleaned by the message sanitiser (no
/// `<base>`, no meta refresh, no names that shadow the document), under the reader's CSP with
/// remote content blocked and no script (`script-src 'none'`: a file's own scripts, handlers and
/// `javascript:` links never run; a policy of its own can only narrow this one), on white.
pub fn doc_page(body: &str) -> String {
    doc_page_with_remote(body, false, "")
}

fn doc_page_with_remote(body: &str, allow: bool, header: &str) -> String {
    format!("<!DOCTYPE html><html><head><meta charset=\"utf-8\">{}<base target=_blank><style>html,body{{background:{};color:#1f2328}}\
        body{{margin:18px;font-family:'Segoe UI',system-ui,sans-serif;font-size:14px;line-height:1.45;overflow-wrap:anywhere}}\
        img{{max-width:100%;height:auto}}pre{{white-space:pre-wrap;font-family:Consolas,'Cascadia Mono',monospace;font-size:13px;margin:0}}</style></head><body>{header}{}</body></html>",
        crate::csp_with(allow, None), crate::mailview::FILE_BG, crate::mailview::sanitize_mail_html_opts(body, false))
}

/// The text of a file's page when there is no web view to show it in: an .eml's header, then
/// the body's text.
pub fn doc_text(body: &str, head: Option<&EmlHead>) -> String {
    let mut out = String::new();
    if let Some(h) = head {
        out.push_str(&h.subject);
        out.push('\n');
        for (k, v) in [("From", &h.from), ("To", &h.to), ("Cc", &h.cc), ("Date", &h.date), ("Attachments", &h.atts)] {
            if !v.is_empty() { out.push_str(&format!("{k}: {v}\n")); }
        }
        out.push('\n');
    }
    out.push_str(&crate::html_to_text(body));
    out
}

/// Whether a file of this name, declared type and size is previewed in the app: its kind, or
/// the message shown instead (Bulwark FilePreviewModal / ImagePreviewModal).
pub fn preview_start(name: &str, decl: &str, size: u64) -> Result<Kind, &'static str> {
    match plan(name, decl, size) {
        Plan::External(Kind::Audio | Kind::Video | Kind::Svg) => Err("This file opens in another app."),
        Plan::External(_) => Err("There is no preview for this file."),
        Plan::Preview(_, false) => Err("This file is too large to preview."),
        Plan::Preview(k, true) => Ok(k),
    }
}

/// The preview's subtitle: "12 KB · PNG file".
pub fn preview_sub(name: &str, mime: &str, size: u64) -> String {
    format!("{} · {}", crate::human_size(size), kind_of(name, false, mime))
}

/// The note under a text preview that was cut.
pub const CUT_NOTE: &str = "Only the beginning of the file is shown. Download it to see all of it.";

/// Load the preview of a file of kind `kind` (blocking). An .eml is parsed by the server
/// (Email/parse); everything else is downloaded and decoded here.
pub fn load_preview(c: &Client, acc: &str, blob: &str, mime: &str, kind: Kind) -> Shown {
    load_preview_with(c, acc, blob, mime, kind, files_allow_remote())
}

/// [`load_preview`], with whether a document's page may load remote content: never for a mail
/// attachment (`Remote::Never`), the reader's policy for a file in Files.
pub fn load_preview_with(c: &Client, acc: &str, blob: &str, mime: &str, kind: Kind, allow_remote: bool) -> Shown {
    (|| -> Result<Shown, String> {
        if kind == Kind::Eml { return Ok(eml_preview_with(&crate::reader::parse_eml_preview(c, acc, blob)?, allow_remote)); }
        // the server reads the calendar (in the blob's own account); one it cannot read shows as
        // its text
        if kind == Kind::Calendar {
            if let Ok(events) = crate::cal_extra::parse_ics_blob(c, acc, blob) { return Ok(calendar_preview(&events)); }
        }
        let bytes = match kind {
            Kind::Text | Kind::Markdown | Kind::Csv | Kind::Calendar => c.download_prefix(acc, blob, mime, TEXT_SHOW_BYTES)?,
            Kind::Contacts => c.download_capped(acc, blob, "text/vcard", MAX_CARD_BYTES as usize)?,
            Kind::Pdf => c.download_capped(acc, blob, "application/pdf", MAX_IMAGE_BYTES as usize)?,
            Kind::Html => c.download_capped(acc, blob, "text/html", MAX_HTML_BYTES as usize)?,
            _ => c.download_capped(acc, blob, mime, MAX_IMAGE_BYTES as usize)?,
        };
        Ok(preview_bytes_with(&bytes, mime, kind, allow_remote))
    })().unwrap_or_else(Shown::Error)
}

pub fn eml_preview(m: &Value) -> Shown { eml_preview_with(m, files_allow_remote()) }

/// [`eml_preview`], with whether its page may load remote content.
pub fn eml_preview_with(m: &Value, allow: bool) -> Shown {
    let atts = m["attachments"].as_array().map(|l| l.iter().map(|a|
        format!("{} ({})", no_bidi(a["name"].as_str().unwrap_or("attachment")), crate::human_size(a["size"].as_u64().unwrap_or(0)))
    ).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let subject = no_bidi(m["subject"].as_str().unwrap_or(""));
    let head = EmlHead {
        from: addrs(&m["from"]), to: addrs(&m["to"]), cc: addrs(&m["cc"]),
        date: crate::mail::parse_time(&m["sentAt"]).map(|t| crate::settings::long_stamp(&t)).unwrap_or_default(),
        subject: if subject.is_empty() { "(no subject)".into() } else { subject }, atts,
    };
    let mut header = format!("<header><h2>{}</h2>", crate::esc(&head.subject));
    for (label, value) in [("From", &head.from), ("To", &head.to), ("Cc", &head.cc), ("Date", &head.date), ("Attachments", &head.atts)] {
        if !value.is_empty() { header.push_str(&format!("<div><strong>{label}</strong> {}</div>", crate::esc(value))); }
    }
    header.push_str("</header><hr>");
    let cut = crate::reader::displayed_truncated(m);
    if cut { header.push_str(&format!("<p><strong>{}</strong></p>", crate::esc(CUT_NOTE))); }
    // An imported message can claim any From address: at most the reader's global allow
    // policy (`eml_preview`) until the sender can be authenticated, nothing for an attachment.
    let body = crate::body_html(m);
    Shown::Doc { page: doc_page_with_remote(&body, allow, &header), body, head: Some(head), cut }
}

fn files_allow_remote() -> bool {
    crate::trust::loads_on_open(crate::trust::policy(&crate::settings::snapshot()), false)
}

fn binary_text(bytes: &[u8], mime: &str) -> bool {
    let unicode = bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff])
        || charset(mime).is_some_and(|name| name.starts_with("utf-16"));
    if unicode { return false; }
    let sample = &bytes[..bytes.len().min(8192)];
    sample.contains(&0) || sample.iter().filter(|b| matches!(**b, 1..=8 | 11..=12 | 14..=31)).count() * 8 > sample.len()
}

pub fn preview_bytes(bytes: &[u8], mime: &str, kind: Kind) -> Shown { preview_bytes_with(bytes, mime, kind, files_allow_remote()) }

/// [`preview_bytes`], with whether an HTML file's page may load remote content.
pub fn preview_bytes_with(bytes: &[u8], mime: &str, kind: Kind, allow_remote: bool) -> Shown {
    match kind {
        Kind::Image => decode_image(bytes, SHOW_EDGE).map(Shown::Image).unwrap_or_else(Shown::Error),
        Kind::Pdf if bytes.starts_with(b"%PDF-") => Shown::Pdf(bytes.to_vec()),
        Kind::Pdf => Shown::Error("This file does not have a PDF header.".into()),
        Kind::Html => {
            let (body, _) = decode_text(bytes, mime, MAX_HTML_BYTES as usize);
            Shown::Doc { page: doc_page_with_remote(&body, allow_remote, ""), body, head: None, cut: false }
        }
        Kind::Eml => Shown::Error("The message preview requires the server's mail parser.".into()),
        _ if binary_text(bytes, mime) => Shown::Error("This file contains binary data. Download it to open it.".into()),
        Kind::Markdown => { let (text, cut) = decode_text(bytes, mime, TEXT_SHOW_BYTES); Shown::Markdown(text, cut) }
        Kind::Csv => { let (text, cut) = decode_text(bytes, mime, TEXT_SHOW_BYTES); Shown::Markdown(csv_markdown(&text, cut), false) }
        Kind::Contacts => {
            let (text, _) = decode_text(bytes, mime, MAX_CARD_BYTES as usize);
            let (cards, report) = crate::vcard::parse_report(&text);
            if cards.is_empty() { return Shown::Error("There are no contacts in this file.".into()); }
            Shown::Markdown(contacts_markdown(&cards, report.cards_truncated || report.file_too_large), false)
        }
        // (the events come from the server, `load_preview`): without it, the file's text
        _ => { let (text, cut) = decode_text(bytes, mime, TEXT_SHOW_BYTES); Shown::Text(text, cut) }
    }
}

// ---------------------------------------------------------------- tables, contacts, events (pure)

/// The rows of a CSV preview; the rest is left to Download.
pub const CSV_MAX_ROWS: usize = 1000;
/// The columns of a CSV preview.
pub const CSV_MAX_COLS: usize = 50;
/// A cell's text in a CSV preview, in characters.
const CSV_CELL_CHARS: usize = 200;
/// The contacts or events one preview lists.
pub const MAX_LISTED: usize = 200;
/// An event's description in a calendar preview, in characters.
const DESCRIPTION_CHARS: usize = 2000;

/// `s` as Markdown text that reads as itself: every ASCII punctuation mark escaped (no markup, no
/// HTML, no link syntax), line breaks as spaces.
pub fn md_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '\n' | '\r' | '\t' => out.push(' '),
            c if c.is_ascii_punctuation() => { out.push('\\'); out.push(c); }
            c => out.push(c),
        }
    }
    out
}

fn clip_chars(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max { return s.to_string(); }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// The separator a CSV file uses: the one of comma, semicolon and tab that its first line has
/// most of outside quotes (comma when none).
fn csv_separator(text: &str) -> char {
    let line = text.lines().next().unwrap_or("");
    let mut quoted = false;
    let mut counts = [0usize; 3];
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => counts[0] += 1,
            ';' if !quoted => counts[1] += 1,
            '\t' if !quoted => counts[2] += 1,
            _ => {}
        }
    }
    let best = (0..3).max_by_key(|&i| (counts[i], 3 - i)).unwrap_or(0);
    if counts[best] == 0 { ',' } else { [',', ';', '\t'][best] }
}

/// The rows of a CSV text (RFC 4180: quoted fields, doubled quotes, line breaks inside quotes),
/// at most `max_rows`; true when there were more.
pub fn csv_rows(text: &str, sep: char, max_rows: usize) -> (Vec<Vec<String>>, bool) {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let (mut row, mut field) = (Vec::new(), String::new());
    let (mut quoted, mut was_quoted) = (false, false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => { chars.next(); field.push('"'); }
                '"' => quoted = false,
                '\n' => field.push(' '),
                c => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() && !was_quoted => { quoted = true; was_quoted = true; }
            c if c == sep => { row.push(std::mem::take(&mut field)); was_quoted = false; }
            '\n' => {
                row.push(std::mem::take(&mut field));
                was_quoted = false;
                if rows.len() == max_rows { return (rows, true); }
                rows.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() || was_quoted {
        row.push(field);
        if rows.len() == max_rows { return (rows, true); }
        rows.push(row);
    }
    (rows, false)
}

/// A CSV or TSV file as a Markdown table: its first row the header, at most [`CSV_MAX_ROWS`] rows
/// of [`CSV_MAX_COLS`] columns, every cell's text escaped. `cut`: the text is the beginning of
/// the file (its last line may be half a row, and is left out). Empty when there are no rows.
pub fn csv_markdown(text: &str, cut: bool) -> String {
    let (mut rows, more) = csv_rows(text, csv_separator(text), CSV_MAX_ROWS);
    if cut && !more && rows.len() > 1 { rows.pop(); }
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.is_empty() || cols == 0 || (rows.len() == 1 && rows[0].iter().all(|c| c.trim().is_empty())) { return String::new(); }
    let shown = cols.min(CSV_MAX_COLS);
    let line = |row: &[String]| {
        let mut l = String::from("|");
        for i in 0..shown {
            let cell = row.get(i).map(|c| md_escape(&clip_chars(&no_bidi(c), CSV_CELL_CHARS))).unwrap_or_default();
            l.push(' ');
            l.push_str(&cell);
            l.push_str(" |");
        }
        l.push('\n');
        l
    };
    let mut md = line(&rows[0]);
    md.push('|');
    for _ in 0..shown { md.push_str(" --- |"); }
    md.push('\n');
    for row in &rows[1..] { md.push_str(&line(row)); }
    let mut notes = Vec::new();
    if more || cut { notes.push(format!("Only the first {} rows are shown. Download the file to see all of it.", rows.len() - 1)); }
    if cols > shown { notes.push(format!("Only the first {shown} of {cols} columns are shown.")); }
    for n in notes { md.push_str(&format!("\n{}\n", md_escape(&n))); }
    md
}

/// A .vcf file's contacts as a Markdown page: each one's name, then its addresses, phones,
/// organisation, postal address, birthday and note (all text escaped). `more`: the file had more
/// than the parser keeps.
pub fn contacts_markdown(cards: &[Value], more: bool) -> String {
    let mut md = String::new();
    for card in cards.iter().take(MAX_LISTED) {
        let d = crate::contacts::detail_of(card);
        let name = if d.name.trim().is_empty() { "(no name)".to_string() } else { clip_chars(&no_bidi(&d.name), 200) };
        md.push_str(&format!("## {}\n\n", md_escape(&name)));
        let org = [d.company.trim(), d.title.trim()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        for (label, value) in [("Email", d.emails.as_str()), ("Phone", d.phones.as_str()), ("Organization", org.as_str()),
            ("Address", d.address.as_str()), ("Birthday", d.birthday.as_str()), ("Note", d.notes.as_str())] {
            let value = clip_chars(&no_bidi(value), DESCRIPTION_CHARS);
            if !value.is_empty() { md.push_str(&format!("- **{label}:** {}\n", md_escape(&value))); }
        }
        md.push('\n');
    }
    if more || cards.len() > MAX_LISTED {
        md.push_str(&md_escape(&format!("Only the first {} contacts are shown.", cards.len().min(MAX_LISTED))));
        md.push('\n');
    }
    md
}

/// An .ics file's events (as CalendarEvent/parse returns them) as a Markdown page: each one's
/// title, when, where, organiser and description (all text escaped).
pub fn calendar_markdown(events: &[Value], zone: &str) -> String {
    let mut md = String::new();
    for ev in events.iter().take(MAX_LISTED) {
        let title = ev["title"].as_str().map(no_bidi).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "(untitled event)".into());
        md.push_str(&format!("## {}\n\n", md_escape(&clip_chars(&title, 200))));
        let organizer = crate::invite::organizer(ev).map(|(name, email)| {
            if name != email && !email.is_empty() { format!("{name} <{email}>") } else { name }
        }).unwrap_or_default();
        for (label, value) in [("When", crate::invite::when(ev, zone)), ("Where", crate::invite::location(ev)), ("Organizer", organizer)] {
            let value = clip_chars(&no_bidi(&value), 500);
            if !value.is_empty() { md.push_str(&format!("- **{label}:** {}\n", md_escape(&value))); }
        }
        let description = ev["description"].as_str().map(no_bidi).unwrap_or_default();
        let description = clip_chars(&description, DESCRIPTION_CHARS);
        if !description.is_empty() { md.push_str(&format!("\n{}\n", md_escape(&description))); }
        md.push('\n');
    }
    if events.len() > MAX_LISTED {
        md.push_str(&md_escape(&format!("Only the first {MAX_LISTED} of {} events are shown.", events.len())));
        md.push('\n');
    }
    md
}

/// The preview of a calendar's events (in this computer's time zone).
pub fn calendar_preview(events: &[Value]) -> Shown {
    if events.is_empty() { return Shown::Error("There are no events in this file.".into()); }
    Shown::Markdown(calendar_markdown(events, &iana_time_zone::get_timezone().unwrap_or_default()), false)
}

pub fn thumb_key(node: &Value) -> Option<String> {
    let blob = node["blobId"].as_str().filter(|b| !b.is_empty())?;
    Some(format!("{}:{blob}", crate::files::acc_of(node)))
}

/// Whether opening the file shows it in the app (images, text, .eml); else the default app.
pub fn opens_in_app(n: &Value) -> bool {
    let decl = n["type"].as_str().or(n["mediaType"].as_str()).unwrap_or("");
    matches!(plan(n["name"].as_str().unwrap_or(""), decl, n["size"].as_u64().unwrap_or(0)), Plan::Preview(..))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hostile_html_file_gets_the_readers_policy_and_cleaning() {
        let hostile = "<script>window.ipc.postMessage('x')</script><base href=\"https://evil.example/\">            <meta http-equiv=\"refresh\" content=\"0;url=https://evil.example/\"><img name=\"URL\" src=\"https://track.example/p.gif\">            <a href=\"javascript:alert(1)\">x</a><p onclick=\"alert(1)\">Hello</p>";
        let p = doc_page(hostile);
        // one policy, ahead of the file's own markup: no script at all, nothing remote, no frames
        let csp_at = p.find("Content-Security-Policy").expect("a CSP");
        assert!(csp_at < p.find("<body>").unwrap());
        assert!(p.contains("default-src 'none'") && p.contains("script-src 'none'") && p.contains("img-src data:;") && p.contains("style-src 'unsafe-inline';"), "{p}");
        assert!(p.contains("font-src data:;") && p.contains("frame-src 'none'") && p.contains("base-uri 'none'") && p.contains("form-action 'none'"), "{p}");
        assert!(!p.contains("'sha256-") && !p.contains("http: https:"), "{p}");
        // the message sanitiser ran: no <base>, no meta refresh, no name that shadows the document
        let body = &p[p.find("<body>").unwrap()..];
        assert!(!body.to_ascii_lowercase().contains("<base"), "{body}");
        assert!(!body.to_ascii_lowercase().contains("refresh"), "{body}");
        assert!(!body.contains("name=\"URL\""), "{body}");
        assert_eq!(p.matches("<base").count(), 1, "only our target=_blank");
        assert!(p.contains("background:#ffffff"));
    }

    #[test]
    fn without_webview2_a_file_shows_as_text_with_its_header() {
        let h = EmlHead { from: "Ann <ann@example.test>".into(), to: "bob@example.test".into(), cc: String::new(), date: "Mon 02 Nov 2026, 10:00".into(), subject: "Hi".into(), atts: "a.pdf (1 KB)".into() };
        let t = doc_text("<p>Hello <b>there</b></p>", Some(&h));
        assert!(t.starts_with("Hi
From: Ann <ann@example.test>
To: bob@example.test
Date: Mon 02 Nov 2026, 10:00
Attachments: a.pdf (1 KB)

"), "{t}");
        assert!(t.contains("Hello there") && !t.contains("Cc:"), "{t}");
        assert_eq!(doc_text("<p>x</p>", None), "x");
    }

    #[test]
    fn an_eml_preview_reports_a_body_truncated_by_email_parse() {
        let mut m = json!({"textBody": [{"partId": "1", "type": "text/plain"}],
            "bodyValues": {"1": {"value": "beginning", "isTruncated": true}}});
        assert!(matches!(eml_preview(&m), Shown::Doc { page, cut: true, .. }
            if page.find(CUT_NOTE).zip(page.find("beginning</pre>")).is_some_and(|(note, body)| note < body)));
        m["bodyValues"]["1"]["isTruncated"] = json!(false);
        assert!(matches!(eml_preview(&m), Shown::Doc { page, cut: false, .. } if !page.contains(CUT_NOTE)));
    }

    fn e(name: &str, dir: bool, size: u64, modified: i64) -> Entry { Entry::new(name, dir, size, modified) }

    fn names(items: &[Entry], order: &[usize]) -> Vec<String> { order.iter().map(|&i| items[i].name.clone()).collect() }

    fn sample() -> Vec<Entry> {
        vec![
            e("b10.txt", false, 300, 3_000), e("B2.txt", false, 100, 1_000), e("a.txt", false, 200, 2_000),
            e("Zeta", true, 0, 5_000), e("alpha", true, 0, 4_000), e(".env", false, 10, 9_000), e(".git", true, 0, 9_000),
        ]
    }

    #[test]
    fn sorting_by_name_is_natural_and_puts_folders_first_both_ways() {
        let items = sample();
        let asc = arrange(&items, false, "", SortKey::Name, Dir::Asc);
        assert_eq!(names(&items, &asc), ["alpha", "Zeta", "a.txt", "B2.txt", "b10.txt"]);
        let desc = arrange(&items, false, "", SortKey::Name, Dir::Desc);
        assert_eq!(names(&items, &desc), ["Zeta", "alpha", "b10.txt", "B2.txt", "a.txt"]);
    }

    #[test]
    fn sorting_by_size_and_date_with_name_ties() {
        let items = sample();
        assert_eq!(names(&items, &arrange(&items, false, "", SortKey::Size, Dir::Asc)), ["alpha", "Zeta", "B2.txt", "a.txt", "b10.txt"]);
        assert_eq!(names(&items, &arrange(&items, false, "", SortKey::Size, Dir::Desc)), ["Zeta", "alpha", "b10.txt", "a.txt", "B2.txt"]);
        assert_eq!(names(&items, &arrange(&items, false, "", SortKey::Modified, Dir::Asc)), ["alpha", "Zeta", "B2.txt", "a.txt", "b10.txt"]);
        assert_eq!(names(&items, &arrange(&items, false, "", SortKey::Modified, Dir::Desc)), ["Zeta", "alpha", "b10.txt", "a.txt", "B2.txt"]);
        // equal sizes fall back to the name, turned round with the direction
        let same = vec![e("b", false, 5, 0), e("a", false, 5, 0), e("C", false, 5, 0)];
        assert_eq!(names(&same, &arrange(&same, true, "", SortKey::Size, Dir::Asc)), ["a", "b", "C"]);
        assert_eq!(names(&same, &arrange(&same, true, "", SortKey::Size, Dir::Desc)), ["C", "b", "a"]);
        // a missing date counts as 0, the oldest
        let dates = vec![e("x", false, 0, 0), e("y", false, 0, 7)];
        assert_eq!(names(&dates, &arrange(&dates, true, "", SortKey::Modified, Dir::Asc)), ["x", "y"]);
    }

    #[test]
    fn names_compare_like_locale_compare() {
        assert_eq!(natural("file2", "file10"), Ordering::Less);
        assert_eq!(natural("file010", "file10"), Ordering::Equal);
        assert_eq!(natural(&fold("Été"), &fold("ete")), Ordering::Equal);
        assert_eq!(natural("a b", "ab"), Ordering::Less);
        assert_eq!(natural("_x", "1x"), Ordering::Less);
        assert_eq!(natural("1x", "ax"), Ordering::Less);
        // the tie-break: accents, then lower case first
        assert_eq!(tie(&e("a", false, 0, 0), &e("A", false, 0, 0)), Ordering::Less);
        assert_eq!(tie(&e("e", false, 0, 0), &e("é", false, 0, 0)), Ordering::Less);
        assert_eq!(tie(&e("x", false, 0, 0), &e("x", false, 0, 0)), Ordering::Equal);
    }

    #[test]
    fn hidden_files_are_left_out_unless_shown() {
        let items = sample();
        assert!(!names(&items, &arrange(&items, false, "", SortKey::Name, Dir::Asc)).iter().any(|n| n.starts_with('.')));
        let all = names(&items, &arrange(&items, true, "", SortKey::Name, Dir::Asc));
        assert_eq!(all, [".git", "alpha", "Zeta", ".env", "a.txt", "B2.txt", "b10.txt"]);
        assert!(is_hidden(".bashrc") && !is_hidden("a.b") && !is_hidden(""));
    }

    #[test]
    fn search_filters_the_folder_by_name_ignoring_case() {
        let items = sample();
        assert_eq!(names(&items, &arrange(&items, false, "B", SortKey::Name, Dir::Asc)), ["B2.txt", "b10.txt"]);
        assert_eq!(names(&items, &arrange(&items, false, "TXT", SortKey::Name, Dir::Asc)), ["a.txt", "B2.txt", "b10.txt"]);
        // a hidden file stays hidden while searching
        assert!(arrange(&items, false, "env", SortKey::Name, Dir::Asc).is_empty());
        assert_eq!(names(&items, &arrange(&items, true, "env", SortKey::Name, Dir::Asc)), [".env"]);
        assert!(matches("Ärger.txt", "ärg") && matches("x", "") && !matches("x", "y"));
    }

    #[test]
    fn column_heads_turn_the_order_round_or_start_a_new_one() {
        assert_eq!(sort_click((SortKey::Name, Dir::Asc), SortKey::Name), (SortKey::Name, Dir::Desc));
        assert_eq!(sort_click((SortKey::Name, Dir::Desc), SortKey::Name), (SortKey::Name, Dir::Asc));
        assert_eq!(sort_click((SortKey::Name, Dir::Asc), SortKey::Size), (SortKey::Size, Dir::Desc));
        assert_eq!(sort_click((SortKey::Size, Dir::Asc), SortKey::Modified), (SortKey::Modified, Dir::Desc));
        assert_eq!(sort_click((SortKey::Size, Dir::Desc), SortKey::Name), (SortKey::Name, Dir::Asc));
    }

    #[test]
    fn settings_follow_bulwark_defaults_and_normalisation() {
        let d = FilesSettings::normalize(None);
        assert_eq!(d, FilesSettings::default());
        assert!(!d.grid && d.show_icons && d.colored_icons && d.sort_key == SortKey::Name && d.sort_dir == Dir::Asc && !d.show_hidden && d.show_thumbnails);
        let s = FilesSettings::normalize(Some(&json!({"defaultViewMode": "grid", "defaultSortKey": "size", "defaultSortDir": "desc", "showHiddenFiles": true,
            "showIcons": "yes", "coloredIcons": false, "showThumbnails": 0, "extra": 1})));
        assert!(s.grid && s.sort_key == SortKey::Size && s.sort_dir == Dir::Desc && s.show_hidden && !s.colored_icons);
        // a value of the wrong kind keeps the default
        assert!(s.show_icons && s.show_thumbnails);
        assert_eq!(FilesSettings::normalize(Some(&json!([1, 2]))), FilesSettings::default());
        assert_eq!(FilesSettings::normalize(Some(&s.to_json())), s);
    }

    #[test]
    fn settings_rows_map_to_the_object_fields() {
        let labels = ["Show files as", "Default sort", "Sort direction", "Show file icons", "Coloured icons", "Show thumbnails", "Show hidden files"];
        let keys: Vec<&str> = labels.iter().map(|l| row_key(l).unwrap()).collect();
        assert_eq!(keys, ["files:defaultViewMode", "files:defaultSortKey", "files:defaultSortDir", "files:showIcons", "files:coloredIcons", "files:showThumbnails", "files:showHiddenFiles"]);
        assert!(row_key("Show file").is_none());
        assert_eq!(row_options("files:defaultViewMode").unwrap().iter().map(|o| o.1).collect::<Vec<_>>(), ["List", "Grid"]);
        assert_eq!(row_options("files:defaultSortKey").unwrap().len(), 3);
        assert_eq!(row_options("files:defaultSortDir").unwrap()[1].0, json!("desc"));
        assert!(row_options("files:showIcons").is_none());
        let mut p = Map::new();
        assert_eq!(row_value(&p, "files:defaultViewMode"), json!("list"));
        assert!(set_field(&mut p, "files:defaultViewMode", &json!("grid")));
        assert!(set_field(&mut p, "showHiddenFiles", &json!(true)));
        assert!(!set_field(&mut p, "files:defaultSortKey", &json!("colour")));
        assert!(!set_field(&mut p, "files:nope", &json!(true)));
        assert_eq!(row_value(&p, "files:defaultViewMode"), json!("grid"));
        assert_eq!(row_value(&p, "files:showHiddenFiles"), json!(true));
        assert_eq!(p[SETTINGS_KEY]["defaultSortKey"], json!("name"));
        assert_eq!(p[SETTINGS_KEY].as_object().unwrap().len(), 7);
    }

    #[test]
    fn preview_kinds_follow_bulwark() {
        assert_eq!(preview_kind("a.PNG", ""), Kind::Image);
        assert_eq!(preview_kind("photo", "image/jpeg"), Kind::Image);
        assert_eq!(preview_kind("logo.svg", "application/octet-stream"), Kind::Svg);
        assert_eq!(preview_kind("x", "image/svg+xml; charset=utf-8"), Kind::Svg);
        assert_eq!(preview_kind("page.htm", ""), Kind::Html);
        assert_eq!(preview_kind("mail.eml", ""), Kind::Eml);
        assert_eq!(preview_kind("fwd", "message/rfc822"), Kind::Eml);
        assert_eq!(preview_kind("r.pdf", ""), Kind::Pdf);
        assert_eq!(preview_kind("s.mp3", ""), Kind::Audio);
        assert_eq!(preview_kind("m.mkv", ""), Kind::Video);
        assert_eq!(preview_kind("README.md", ""), Kind::Markdown);
        assert_eq!(preview_kind("data.json", ""), Kind::Text);
        assert_eq!(preview_kind("x.bin", "application/json"), Kind::Text);
        assert_eq!(preview_kind("notes", "text/plain"), Kind::Text);
        assert_eq!(preview_kind("a.docx", ""), Kind::Unsupported);
        assert_eq!(preview_kind(".env", ""), Kind::Unsupported);
    }

    #[test]
    fn an_attachments_page_never_loads_remote_content_whatever_the_policy() {
        let html = b"<p>Hi</p><img src=\"https://track.example/p.gif\">".as_slice();
        let Shown::Doc { page, .. } = preview_bytes_with(html, "text/html", Kind::Html, false) else { panic!("no page") };
        assert!(page.contains("img-src data:;") && !page.contains("http: https:"), "{page}");
        let Shown::Doc { page, .. } = preview_bytes_with(html, "text/html", Kind::Html, true) else { panic!("no page") };
        assert!(page.contains("img-src http: https: data:"), "the Files policy may allow it: {page}");
        let m = json!({"htmlBody": [{"partId": "1", "type": "text/html"}], "bodyValues": {"1": {"value": "<img src=\"https://track.example/p.gif\">"}}});
        let Shown::Doc { page, .. } = eml_preview_with(&m, false) else { panic!("no page") };
        assert!(page.contains("img-src data:;") && !page.contains("http: https:"), "{page}");
    }

    #[test]
    fn attachment_kinds_add_tables_contacts_events_code_and_tiff() {
        assert_eq!(preview_kind("report.csv", "application/octet-stream"), Kind::Csv);
        assert_eq!(preview_kind("data", "text/csv; charset=utf-8"), Kind::Csv);
        assert_eq!(preview_kind("table.TSV", ""), Kind::Csv);
        assert_eq!(preview_kind("card.vcf", ""), Kind::Contacts);
        assert_eq!(preview_kind("x", "text/x-vcard"), Kind::Contacts);
        assert_eq!(preview_kind("invite.ics", ""), Kind::Calendar);
        assert_eq!(preview_kind("x", "text/calendar; method=REQUEST"), Kind::Calendar);
        for code in ["main.rs", "a.py", "run.ps1", "fix.patch", "a.cpp"] { assert_eq!(preview_kind(code, ""), Kind::Text, "{code}"); }
        assert_eq!(plan("scan.tiff", "image/tiff", 10), Plan::Preview(Kind::Image, true));
        assert_eq!(plan("a.csv", "", MAX_TEXT_BYTES + 1), Plan::Preview(Kind::Csv, false));
        assert_eq!(plan("a.vcf", "", MAX_CARD_BYTES + 1), Plan::Preview(Kind::Contacts, false));
        assert_eq!(plan("a.ics", "", MAX_TEXT_BYTES), Plan::Preview(Kind::Calendar, true));
        // office documents, archives and programs stay with another app
        for other in ["a.docx", "a.xlsx", "a.pptx", "a.odt", "a.zip", "a.exe", "a.hta"] {
            assert!(matches!(plan(other, "", 10), Plan::External(Kind::Unsupported)), "{other}");
        }
    }

    #[test]
    fn a_tiff_picture_decodes() {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(4, 3, image::Rgba([10, 20, 30, 255])).write_to(&mut out, image::ImageFormat::Tiff).unwrap();
        assert!(matches!(preview_bytes(out.get_ref(), "image/tiff", Kind::Image), Shown::Image(i) if i.width() == 4 && i.height() == 3));
    }

    #[test]
    fn markdown_escaping_leaves_no_markup() {
        assert_eq!(md_escape("a|b *c* [x](javascript:y) <b>"), "a\\|b \\*c\\* \\[x\\]\\(javascript\\:y\\) \\<b\\>");
        assert_eq!(md_escape("one\ntwo\tthree"), "one two three");
        assert_eq!(md_escape("Grüße 2026"), "Grüße 2026");
    }

    #[test]
    fn csv_rows_follow_rfc_4180() {
        let (rows, more) = csv_rows("a,\"b,c\",\"say \"\"hi\"\"\"\n1,\"two\nlines\",3\n", ',', 10);
        assert!(!more);
        assert_eq!(rows, vec![vec!["a".to_string(), "b,c".into(), "say \"hi\"".into()], vec!["1".into(), "two lines".into(), "3".into()]]);
        let (rows, more) = csv_rows("1\n2\n3\n", ',', 2);
        assert!(more && rows.len() == 2);
        assert_eq!(csv_separator("a;b;c\n1;2;3"), ';');
        assert_eq!(csv_separator("a\tb\n"), '\t');
        assert_eq!(csv_separator("\"x;y\",z"), ',');
        assert_eq!(csv_separator("single"), ',');
    }

    #[test]
    fn a_csv_file_previews_as_an_escaped_table_with_caps() {
        let md = csv_markdown("Name,Note\nAnn,<script>alert(1)</script>\nBob,a|b\n", false);
        assert_eq!(md.lines().next(), Some("| Name | Note |"));
        assert_eq!(md.lines().nth(1), Some("| --- | --- |"));
        assert!(md.contains("\\<script\\>") && md.contains("a\\|b") && !md.contains("<script>"), "{md}");
        // the toolkit's renderer reads it as a table
        let doc = mdshared_md_core::parse(&md);
        assert!(doc.blocks.iter().any(|b| b.kind == mdshared_md_core::model::BlockKind::Table), "{md}");
        // the escapes are gone from the drawn text: the cell reads as typed, and nothing is a link
        assert!(doc.text.contains("<script>alert(1)</script>") && doc.text.contains("a|b") && !doc.text.contains('\\'), "{}", doc.text);
        assert!(doc.links.is_empty());
        // rows past the cap, and a cut file's half row, are left out and said so
        let long: String = (0..CSV_MAX_ROWS + 5).map(|i| format!("{i},x\n")).collect();
        let md = csv_markdown(&long, false);
        assert_eq!(md.lines().filter(|l| l.starts_with('|')).count(), CSV_MAX_ROWS + 1);
        assert!(md.contains("Only the first 999 rows are shown"), "{md}");
        let md = csv_markdown("a,b\n1,2\n3,4\n5,", true);
        assert!(!md.contains("| 5 |") && md.contains("Only the first 2 rows"), "{md}");
        // a cell cannot turn the text round
        assert!(!csv_markdown("a\nx\u{202E}gpj.exe\n", false).contains('\u{202E}'));
        let wide: String = (0..CSV_MAX_COLS + 3).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
        let md = csv_markdown(&wide, false);
        assert!(md.contains(&format!("Only the first {CSV_MAX_COLS} of {} columns", CSV_MAX_COLS + 3)), "{md}");
        assert_eq!(csv_markdown("", false), "");
        assert!(matches!(preview_bytes(b"MZ\x00\x01\x02", "text/csv", Kind::Csv), Shown::Error(_)));
        assert!(matches!(preview_bytes(b"a,b\n1,2\n", "text/csv", Kind::Csv), Shown::Markdown(md, false) if md.starts_with("| a | b |")));
    }

    #[test]
    fn a_vcf_file_previews_its_contacts() {
        let vcf = b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ann *Example*\r\nBDAY:19900504\r\nEMAIL:ann@example.test\r\nTEL:+1 555 0100\r\nORG:Example Co\r\nEND:VCARD\r\nBEGIN:VCARD\r\nVERSION:3.0\r\nFN:Bob\r\nEND:VCARD\r\n";
        let Shown::Markdown(md, false) = preview_bytes(vcf, "text/vcard", Kind::Contacts) else { panic!("not a contacts page") };
        assert!(md.contains("## Ann \\*Example\\*") && md.contains("## Bob"), "{md}");
        assert!(md.contains("**Email:** ann\\@example\\.test") && md.contains("**Organization:** Example Co"), "{md}");
        assert!(md.contains("**Birthday:** 1990\\-05\\-04"), "{md}");
        assert!(matches!(preview_bytes(b"not a card", "text/vcard", Kind::Contacts), Shown::Error(_)));
    }

    #[test]
    fn an_ics_file_previews_its_events_or_its_text() {
        let events = vec![json!({"@type": "Event", "title": "Review [draft]", "start": "2026-12-17T10:00:00", "duration": "PT1H",
            "locations": {"l": {"name": "Room 3"}}, "description": "Bring <notes>"})];
        let md = calendar_markdown(&events, "");
        assert!(md.starts_with("## Review \\[draft\\]"), "{md}");
        assert!(md.contains("**When:**") && md.contains("**Where:** Room 3") && md.contains("Bring \\<notes\\>"), "{md}");
        assert!(matches!(calendar_preview(&[]), Shown::Error(_)));
        // a hostile duration does not overflow: the start alone
        let huge = vec![json!({"@type": "Event", "title": "x", "start": "2026-12-17T10:00:00", "duration": "P999999999W"}),
            json!({"@type": "Event", "title": "y", "start": "2026-12-17T10:00:00", "duration": "P999999999999999999W"})];
        assert!(calendar_markdown(&huge, "").contains("**When:**"));
        assert_eq!(crate::invite::duration_secs("P999999999999999999W"), None);
        // without the server's parser (a winmail.dat's file, the demo): the file's text
        assert!(matches!(preview_bytes(b"BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n", "text/calendar", Kind::Calendar), Shown::Text(t, false) if t.starts_with("BEGIN:VCALENDAR")));
    }

    #[test]
    fn markdown_previews_carry_their_text_and_refuse_binary() {
        assert!(matches!(preview_bytes(b"# Head\n\ntext".as_slice(), "text/markdown", Kind::Markdown),
            Shown::Markdown(text, false) if text.contains("Head")));
        assert!(matches!(preview_bytes(b"MZ\x00\x01 not text", "text/markdown", Kind::Markdown), Shown::Error(_)));
    }

    #[test]
    fn previews_have_caps_and_pdf_opens_in_app() {
        assert_eq!(plan("a.png", "image/png", 1000), Plan::Preview(Kind::Image, true));
        assert_eq!(plan("a.png", "", MAX_IMAGE_BYTES + 1), Plan::Preview(Kind::Image, false));
        assert_eq!(plan("a.avif", "image/avif", 10), Plan::External(Kind::Image));
        // SVG opens in another app, whatever its size (not drawn in-process)
        assert_eq!(plan("a.svg", "", 10), Plan::External(Kind::Svg));
        assert_eq!(plan("x", "image/svg+xml", 10), Plan::External(Kind::Svg));
        assert_eq!(plan("a.txt", "", MAX_TEXT_BYTES + 1), Plan::Preview(Kind::Text, false));
        assert_eq!(plan("a.eml", "", 10), Plan::Preview(Kind::Eml, true));
        assert_eq!(plan("a.html", "", MAX_HTML_BYTES + 1), Plan::Preview(Kind::Html, false));
        assert_eq!(plan("a.pdf", "application/pdf", 10), Plan::Preview(Kind::Pdf, true));
        assert_eq!(plan("a.mp4", "", 10), Plan::External(Kind::Video));
        assert_eq!(plan("a.zip", "", 10), Plan::External(Kind::Unsupported));
        // thumbnails: image files with a blob, up to 15 MB, when the setting is on
        assert!(can_thumb("a.jpg", "image/jpeg", MAX_THUMB_BYTES, true, true));
        assert!(!can_thumb("a.jpg", "image/jpeg", MAX_THUMB_BYTES + 1, true, true));
        assert!(!can_thumb("a.jpg", "image/jpeg", 10, false, true));
        assert!(!can_thumb("a.jpg", "image/jpeg", 10, true, false));
        assert!(!can_thumb("a.txt", "text/plain", 10, true, true));
        assert!(!can_thumb("a.avif", "image/avif", 10, true, true));
        assert!(!can_thumb("a.svg", "", 10, true, true));
    }

    #[test]
    fn neighbours_go_through_the_listed_files() {
        let order: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(neighbours(&order, "a"), (None, Some("b".into())));
        assert_eq!(neighbours(&order, "b"), (Some("a".into()), Some("c".into())));
        assert_eq!(neighbours(&order, "c"), (Some("b".into()), None));
        assert_eq!(neighbours(&order, "zz"), (None, None));
    }

    #[test]
    fn review_invalid_declared_utf8_uses_the_detector() {
        let bytes = b"The price is \x8010 \x96 that\x92s all.";
        let expected = "The price is €10 – that’s all.";
        assert!(decode_text(bytes, "text/plain", 100).0 == expected);
        assert!(decode_text(bytes, "text/plain; charset=utf-8", 100).0 == expected);
        assert!(decode_text("café".as_bytes(), "text/plain; charset=UTF-8", 4) == ("caf".into(), true));
    }

    #[test]
    fn turkish_file_charset() {
        let bytes = b"Sipari\xfe \xddstanbul";
        for mime in ["text/plain; charset=windows-1254", "text/plain"] {
            assert_eq!(decode_text(bytes, mime, 100).0, "Sipariş İstanbul");
        }
        assert_eq!(decode_text(bytes, "text/plain; charset=windows-1252", 100).0, "Sipariþ Ýstanbul");
    }

    #[test]
    fn text_is_decoded_safely() {
        assert_eq!(decode_text(b"hello\r\nworld\rend", "", 100), ("hello\nworld\nend".into(), false));
        assert_eq!(decode_text("\u{FEFF}é".as_bytes(), "", 100).0, "é");
        assert_eq!(decode_text(&[0xFF, 0xFE, b'h', 0, 0xE9, 0], "", 100).0, "hé");
        assert_eq!(decode_text(&[0xFE, 0xFF, 0, b'h', 0, 0xE9], "", 100).0, "hé");
        assert_eq!(decode_text(&[b'h', 0, b'i', 0], "text/plain; charset=\"UTF-16LE\"", 100).0, "hi");
        // not UTF-8: Windows-1252
        assert_eq!(decode_text(&[0x93, b'q', 0x94, 0xE9, 0x80], "", 100).0, "\u{201C}q\u{201D}é€");
        assert_eq!(decode_text(&[0xE9], "text/plain;charset=iso-8859-1", 100).0, "é");
        // controls are shown, never passed on; tabs stay
        assert_eq!(decode_text(b"a\x00b\x1bc\td", "", 100).0, "a\u{FFFD}b\u{FFFD}c\td");
        // the cap cuts between characters
        let (t, cut) = decode_text("aé".as_bytes(), "", 2);
        assert_eq!((t.as_str(), cut), ("a", true));
        let (t, cut) = decode_text(b"abcdef", "", 4);
        assert_eq!((t.as_str(), cut), ("abcd", true));
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![];
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(w, h, image::Rgba([1, 2, 3, 255])))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn images_are_decoded_within_limits_and_scaled_down() {
        let b = decode_image(&png(400, 100), 200).unwrap();
        assert_eq!((b.width(), b.height()), (200, 50));
        let b = decode_image(&png(30, 20), 200).unwrap();
        assert_eq!((b.width(), b.height()), (30, 20));
        assert!(decode_image(b"not a picture", 200).is_err());
        // a header that claims more pixels than the cap is refused before decoding
        let mut big = png(1, 1);
        // IHDR width and height at bytes 16..24
        big[16..20].copy_from_slice(&20_000u32.to_be_bytes());
        big[20..24].copy_from_slice(&20_000u32.to_be_bytes());
        let crc = crc32fast::hash(&big[12..29]);
        big[29..33].copy_from_slice(&crc.to_be_bytes());
        assert_eq!(decode_image(&big, 200).unwrap_err(), "The picture is too large to preview.");
        let t = thumbnail("a.png", "image/png", &png(600, 300)).unwrap();
        assert_eq!((t.width(), t.height()), (THUMB_EDGE, THUMB_EDGE / 2));
    }

    #[test]
    fn the_thumbnail_cache_is_bounded() {
        let mut c: Lru<u32> = Lru::new(3, 100);
        c.insert("a".into(), 1, 10);
        c.insert("b".into(), 2, 10);
        c.insert("c".into(), 3, 10);
        assert_eq!(c.get("a"), Some(1));
        c.insert("d".into(), 4, 10);
        // b was the least recently used
        assert!(c.contains("a") && !c.contains("b") && c.contains("c") && c.contains("d"));
        assert_eq!(c.len(), 3);
        // the byte bound evicts too
        c.insert("e".into(), 5, 90);
        // c and a go (least recently used first), d and e fill the 100 bytes
        assert!(c.bytes() <= 100 && c.contains("e") && c.contains("d"));
        assert!(!c.contains("a") && !c.contains("c"));
        assert_eq!(c.len(), 2);
        // a value bigger than the whole cache is not kept
        c.insert("f".into(), 6, 101);
        assert!(!c.contains("f") && c.contains("e"));
        // replacing a key keeps the count of bytes right
        c.insert("e".into(), 7, 40);
        assert_eq!((c.len(), c.bytes(), c.get("e")), (2, 50, Some(7)));
    }

    #[test]
    fn details_are_formatted_like_bulwark() {
        assert_eq!(kind_of("Docs", true, ""), "Folder");
        assert_eq!(kind_of("report.pdf", false, "application/pdf"), "PDF file");
        assert_eq!(kind_of("README", false, "text/plain"), "text/plain");
        assert_eq!(kind_of("README", false, ""), "File");
        assert_eq!(type_row("report.pdf", false, "application/pdf"), "application/pdf");
        assert_eq!(type_row("report.pdf", false, ""), "PDF file");
        assert_eq!(type_row("Docs", true, ""), "Folder");
        assert_eq!(folder_summary(0, 0), "No folders, no files");
        assert_eq!(folder_summary(1, 1), "1 folder, 1 file");
        assert_eq!(folder_summary(2, 5), "2 folders, 5 files");
        assert_eq!(path_of(&[]), "/");
        assert_eq!(path_of(&["Docs".into(), "a.txt".into()]), "/Docs/a.txt");
        use chrono::TimeZone;
        let t = chrono::Local.with_ymd_and_hms(2026, 3, 4, 15, 7, 0).unwrap();
        assert_eq!(full_date(t, crate::cal_fmt::DateFmt::default()), "4 Mar 2026, 15:07");
        assert_eq!(full_date(t, crate::cal_fmt::DateFmt::new(crate::cal_fmt::Region::Us, true)), "Mar 4, 2026, 3:07 PM");
        assert_eq!(iso_ms(&json!("2026-01-01T00:00:00Z")), 1_767_225_600_000);
        assert_eq!(iso_ms(&json!("nope")), 0);
        assert_eq!(iso_ms(&Value::Null), 0);
    }

    #[test]
    fn icons_follow_the_type() {
        assert_eq!(icon_kind("a.png").0, "image");
        assert_eq!(icon_kind("a.svg").0, "vector");
        assert_eq!(icon_kind("a.pdf").0, "pdf");
        assert_eq!(icon_kind("a.tar.gz").0, "archive");
        assert_eq!(icon_kind("Makefile").0, "code");
        assert_eq!(icon_kind("a.xlsx").0, "sheet");
        assert_eq!(icon_kind("noext").0, "file");
        assert_eq!(icon_kind(".bashrc").0, "file");
        assert!(icon_path("image").starts_with("M3 3h18"));
        assert!(is_image_name("x.JPG") && !is_image_name("x.pdf"));
    }
}
