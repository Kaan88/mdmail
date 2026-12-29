//! Files depth (ROADMAP Phase 4): download as zip (G-017, Bulwark lib/files-zip.ts), the
//! upload conflict question (G-016, lib/files-upload-conflicts.ts and
//! components/files/upload-conflict-dialog.tsx) and a new text file (G-018,
//! components/files/new-file-dialog.tsx), with the server's naming rules
//! (lib/file-name-rules.ts). The pure parts come first and are tested; the flows below them
//! run an upload, a zip download and a new file against the server. Node helpers and the
//! listing are in src/files.rs.
use crate::files::{acc_of, is_dir, key, mime, parent_key, raw_id};
use crate::jmap::Client;
use crate::jmap_compat::nfc;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{atomic::{AtomicBool, Ordering}, Mutex};

const CAP: &str = "urn:ietf:params:jmap:filenode";

// ---------------------------------------------------------------- names

/// A name not taken among `used`: "name (1).ext", then (2)… (Bulwark getUniqueName,
/// stores/file-store.ts:526-534; uploads, Keep both).
pub fn numbered_name(name: &str, used: &HashSet<String>) -> String {
    if !used.contains(name) { return name.to_string(); }
    let (base, ext) = match name.rfind('.') { Some(i) if i > 0 => (&name[..i], &name[i..]), _ => (name, "") };
    (1..).map(|i| format!("{base} ({i}){ext}")).find(|n| !used.contains(n)).unwrap_or_default()
}

/// Bulwark DEFAULT_BASE_NAME and the dialog's first value (new-file-dialog.tsx:13, 53).
pub const NEW_FILE_BASE: &str = "new-file";
pub fn default_new_file_name() -> String { format!("{NEW_FILE_BASE}.txt") }

/// The naming rules a server publishes in its filenode capability (Stalwart 0.16.6+;
/// lib/file-name-rules.ts:17-45).
#[derive(Clone, Debug, PartialEq)]
pub struct NameRules {
    pub forbidden_chars: String,
    pub forbidden_names: Vec<String>,
    /// Longest name in bytes of UTF-8.
    pub max_bytes: usize,
}

pub fn rules_from(cap: &Value) -> Option<NameRules> {
    if !cap.is_object() { return None; }
    let forbidden_chars = cap["forbiddenNameChars"].as_str().unwrap_or("").to_string();
    let forbidden_names: Vec<String> = cap["forbiddenNodeNames"].as_array().map(|a| a.iter().filter_map(|n| n.as_str().map(String::from)).collect()).unwrap_or_default();
    if forbidden_chars.is_empty() && forbidden_names.is_empty() { return None; }
    let max_bytes = cap["maxSizeFileNodeName"].as_u64().filter(|n| *n > 0).map(|n| n as usize).unwrap_or(255);
    Some(NameRules { forbidden_chars, forbidden_names, max_bytes })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameProblem { Chars(String), Control, TooLong, Reserved }

fn is_control(c: char) -> bool { (c as u32) <= 0x1f || (0x7f..=0x9f).contains(&(c as u32)) }

fn stem(name: &str) -> &str { match name.find('.') { Some(i) if i > 0 => &name[..i], _ => name } }

fn reserved(name: &str, names: &[String]) -> bool {
    let (whole, st) = (name.to_ascii_lowercase(), stem(name).to_ascii_lowercase());
    names.iter().any(|n| { let n = n.to_ascii_lowercase(); n == whole || n == st })
}

/// What the server would refuse in `name` (Bulwark fileNameProblem); None without rules.
pub fn name_problem(name: &str, rules: Option<&NameRules>) -> Option<NameProblem> {
    let r = rules?;
    if name.len() > r.max_bytes { return Some(NameProblem::TooLong); }
    let mut bad: Vec<char> = vec![];
    for c in name.chars() { if r.forbidden_chars.contains(c) && !bad.contains(&c) { bad.push(c); } }
    if !bad.is_empty() { return Some(NameProblem::Chars(bad.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(" "))); }
    if name.chars().any(is_control) { return Some(NameProblem::Control); }
    if reserved(name, &r.forbidden_names) { return Some(NameProblem::Reserved); }
    None
}

/// The message under the name field (Bulwark files.name_* strings).
pub fn problem_text(p: &NameProblem) -> String {
    match p {
        NameProblem::Chars(c) => format!("The server does not allow these characters in names: {c}"),
        NameProblem::Control => "Names cannot contain control characters.".into(),
        NameProblem::TooLong => "This name is too long for the server.".into(),
        NameProblem::Reserved => "This name is reserved on the server.".into(),
    }
}

/// The new-file dialog's error for what is typed: empty says nothing, Create just waits.
pub fn new_file_error(typed: &str, rules: Option<&NameRules>) -> String {
    let t = typed.trim();
    if t.is_empty() { return String::new(); }
    name_problem(t, rules).map(|p| problem_text(&p)).unwrap_or_default()
}

// ---------------------------------------------------------------- zip plan

/// One file of a zip: where it goes inside, and what to fetch.
#[derive(Clone, Debug, PartialEq)]
pub struct ZipFile {
    pub path: String,
    pub acc: String,
    pub blob: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub modified: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ZipPlan {
    pub files: Vec<ZipFile>,
    /// Folders with nothing in them, kept so the zip has the same shape.
    pub empty_folders: Vec<String>,
    /// Bytes to fetch, for the progress.
    pub total_bytes: u64,
}

/// A node neither folder nor file (a Stalwart 1.0 symlink): nothing to pack.
fn is_other(n: &Value) -> bool {
    match (n["nodeType"].as_str(), n["@type"].as_str()) {
        (Some(t), _) => t != "directory" && t != "file",
        (None, Some(t)) => t != "Directory" && t != "File",
        _ => false,
    }
}

/// A name as one segment of a path inside the zip: no separator (Bulwark replaces / and \ with
/// "_"), and no "." or ".." segment or control character an unzip tool could trip on.
pub fn zip_segment(name: &str) -> String {
    let s: String = name.chars().map(|c| if c == '/' || c == '\\' || is_control(c) { '_' } else { c }).collect();
    // "", ".", "..", "  ." and the like: what Windows would trim to nothing
    if s.trim_end_matches(['.', ' ']).is_empty() { "_".into() } else { s }
}

/// What goes into the zip of `keys`: files as they are, folders with everything below them,
/// in the order given and then the order of the listing (Bulwark planZip, files-zip.ts:26-76).
/// A taken path is numbered "name (1).ext".
pub fn plan_zip(nodes: &[Value], keys: &[String]) -> ZipPlan {
    let mut by_parent: HashMap<String, Vec<&Value>> = HashMap::new();
    for n in nodes { by_parent.entry(parent_key(n)).or_default().push(n); }
    let mut plan = ZipPlan::default();
    let mut used: HashSet<String> = HashSet::new();
    let mut seen: HashSet<String> = HashSet::new();
    fn unique(used: &mut HashSet<String>, path: String) -> String {
        if used.insert(path.clone()) { return path; }
        let (dir, name) = match path.rfind('/') { Some(i) => (&path[..=i], &path[i + 1..]), None => ("", path.as_str()) };
        let (base, ext) = match name.rfind('.') { Some(i) if i > 0 => (&name[..i], &name[i..]), _ => (name, "") };
        let next = (1..).map(|i| format!("{dir}{base} ({i}){ext}")).find(|p| !used.contains(p)).unwrap_or_default();
        used.insert(next.clone());
        next
    }
    fn add(n: &Value, prefix: &str, by_parent: &HashMap<String, Vec<&Value>>, plan: &mut ZipPlan, used: &mut HashSet<String>, seen: &mut HashSet<String>) {
        if !seen.insert(key(n)) || is_other(n) { return; }
        let path = unique(used, format!("{prefix}{}", zip_segment(n["name"].as_str().unwrap_or(""))));
        if is_dir(n) {
            let kids = by_parent.get(&key(n)).map(|v| v.as_slice()).unwrap_or(&[]);
            if kids.is_empty() { plan.empty_folders.push(path.clone()); }
            for k in kids { add(k, &format!("{path}/"), by_parent, plan, used, seen); }
            return;
        }
        let Some(blob) = n["blobId"].as_str().filter(|b| !b.is_empty()) else { return };
        let size = n["size"].as_u64().unwrap_or(0);
        plan.files.push(ZipFile { path, acc: acc_of(n), blob: blob.into(), name: n["name"].as_str().unwrap_or("file").into(), mime: mime(n), size, modified: n["modified"].as_str().map(String::from) });
        plan.total_bytes = plan.total_bytes.saturating_add(size);
    }
    let by_key: HashMap<&str, &Value> = nodes.iter().filter_map(|n| n["_key"].as_str().map(|k| (k, n))).collect();
    for k in keys {
        if let Some(n) = by_key.get(k.as_str()) { add(n, "", &by_parent, &mut plan, &mut used, &mut seen); }
    }
    plan
}

/// The zip's name: the item's own for one, the folder's for several (file-browser.tsx:635-636).
pub fn zip_name(item_names: &[String], folder_name: &str) -> String {
    let stem = if item_names.len() == 1 { item_names[0].as_str() } else { folder_name };
    format!("{}.zip", if stem.trim().is_empty() { "Files" } else { stem })
}

/// What this writer can't pack (no ZIP64): more than 65535 entries or 4 GB.
pub fn plan_problem(plan: &ZipPlan) -> Option<&'static str> {
    if plan.files.is_empty() && plan.empty_folders.is_empty() { return Some("There is nothing to download."); }
    if plan.files.len() + plan.empty_folders.len() >= 0xFFFF { return Some("Too many files for one zip."); }
    // deflate may grow data that is packed already a little; keep room for that and the headers
    if plan.total_bytes > u32::MAX as u64 - u32::MAX as u64 / 64 { return Some(crate::zip::TOO_BIG); }
    None
}

fn local_time(iso: Option<&str>) -> chrono::NaiveDateTime {
    iso.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.with_timezone(&chrono::Local).naive_local())
        .unwrap_or_else(|| chrono::Local::now().naive_local())
}

struct ProgressWriter<'a> {
    inner: &'a mut dyn std::io::Write,
    bytes: u64,
    total: u64,
    path: &'a str,
    notify: &'a mut dyn FnMut(f32, &str),
}

impl std::io::Write for ProgressWriter<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(data)?;
        self.bytes = self.bytes.saturating_add(n as u64);
        if self.total > 0 {
            (self.notify)((self.bytes as f32 / self.total as f32).min(0.99), self.path);
        }
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> { self.inner.flush() }
}

/// Write the plan's zip into `out`: empty folders first, then each file as `fetch` streams it
/// (Bulwark buildZip, files-zip.ts:86-115). `progress(fraction, current path)`.
pub fn write_zip<W: std::io::Write>(plan: &ZipPlan, out: W, cancel: &AtomicBool,
    fetch: &mut dyn FnMut(&ZipFile, &mut dyn std::io::Write) -> Result<u64, String>,
    progress: &mut dyn FnMut(f32, &str)) -> Result<W, String> {
    let mut z = crate::zip::StreamZip::new(out);
    for f in &plan.empty_folders { z.add_dir(f, chrono::Local::now().naive_local())?; }
    let mut done = 0u64;
    for f in &plan.files {
        if cancel.load(Ordering::Relaxed) { return Err(crate::zip::CANCELLED.into()); }
        progress(if plan.total_bytes > 0 { done as f32 / plan.total_bytes as f32 } else { 0.0 }, &f.path);
        z.add_file(&f.path, local_time(f.modified.as_deref()), Some(cancel), &mut |w| {
            let mut stream = ProgressWriter { inner: w, bytes: done, total: plan.total_bytes, path: &f.path, notify: progress };
            fetch(f, &mut stream)?;
            done = stream.bytes;
            Ok(())
        })?;
    }
    if cancel.load(Ordering::Relaxed) { return Err(crate::zip::CANCELLED.into()); }
    progress(1.0, "");
    z.finish()
}

// ---------------------------------------------------------------- upload conflicts

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind { File, Folder }

/// A name of an upload that lands right in the target folder: a file, or a folder upload's top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict { pub name: String, pub kind: Kind }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice { Replace, Keep, Skip }

impl Choice {
    pub fn parse(s: &str) -> Option<Choice> { match s { "replace" => Some(Choice::Replace), "keep" => Some(Choice::Keep), "skip" => Some(Choice::Skip), _ => None } }
}

/// What in the folder an upload meets: (name, is a folder, raw id). Symlinks are left out:
/// their name is taken, but they can't be replaced (file-store.ts:508-509).
/// Of two names that only differ in how their accents are stored, the exact NFC one comes last.
pub fn existing_entries(children: &[Value]) -> Vec<(String, bool, String)> {
    exact_last(children.iter().filter(|n| !is_other(n))).into_iter().map(|n| (nfc(n["name"].as_str().unwrap_or("")), is_dir(n), raw_id(n))).collect()
}

/// A folder an older server filled can hold one name in two Unicode forms. Everything that looks
/// a name up takes the last match in this order: the exact NFC name where there is one.
fn exact_last<'a>(nodes: impl Iterator<Item = &'a Value>) -> Vec<&'a Value> {
    let mut nodes: Vec<_> = nodes.collect();
    nodes.sort_by_cached_key(|n| n["name"].as_str().is_some_and(|name| nfc(name) == name));
    nodes
}

/// The node an upload named `name` (NFC) meets in a folder, the one Replace would overwrite.
pub fn met<'a>(children: &'a [Value], name: &str, dir: bool) -> Option<&'a Value> {
    exact_last(children.iter().filter(|n| !is_other(n) && is_dir(n) == dir && n["name"].as_str().is_some_and(|x| nfc(x) == name))).pop()
}

/// What of `incoming` clashes with `existing`, in order; only a file over a file and a folder
/// over a folder, each name once (Bulwark findUploadConflicts).
pub fn find_conflicts(incoming: &[Conflict], existing: &[(String, bool, String)]) -> Vec<Conflict> {
    let mut seen = HashSet::new();
    let mut out = vec![];
    for c in incoming {
        if !seen.insert((c.kind, c.name.clone())) { continue; }
        if existing.iter().any(|(n, dir, _)| *n == c.name && *dir == (c.kind == Kind::Folder)) { out.push(c.clone()); }
    }
    out
}

/// The questions, one at a time; "Do this for all" answers the rest (Bulwark
/// resolveConflictsInTurn).
#[derive(Clone, Debug, Default)]
pub struct Asking {
    pub conflicts: Vec<Conflict>,
    pub at: usize,
    pub choices: HashMap<String, Choice>,
}

impl Asking {
    pub fn new(conflicts: Vec<Conflict>) -> Asking { Asking { conflicts, ..Default::default() } }
    /// The open question and how many are left, this one included.
    pub fn current(&self) -> Option<(&Conflict, usize)> { self.conflicts.get(self.at).map(|c| (c, self.conflicts.len() - self.at)) }
    pub fn answer(&mut self, choice: Choice, all: bool) {
        if all {
            for c in &self.conflicts[self.at.min(self.conflicts.len())..] { self.choices.insert(c.name.clone(), choice); }
            self.at = self.conflicts.len();
        } else if let Some(c) = self.conflicts.get(self.at) {
            self.choices.insert(c.name.clone(), choice);
            self.at += 1;
        }
    }
    pub fn done(&self) -> bool { self.at >= self.conflicts.len() }
}

/// What an upload does with one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// A new node of this name (numbered when the name is taken: Keep both, or no one asked).
    Create(String),
    /// New content for the node there (raw id): same id, same shares.
    Replace(String),
    Skip,
}

/// Every name taken in a folder, a symlink's included (a new node never takes it).
pub fn taken_names(children: &[Value]) -> HashSet<String> {
    children.iter().filter_map(|n| n["name"].as_str().map(nfc)).collect()
}

/// The steps of a file upload into a folder holding `existing`, whose names are `taken`
/// (file-store.ts:1158-1182).
pub fn plan_file_uploads(names: &[String], existing: &[(String, bool, String)], taken: &HashSet<String>, choices: &HashMap<String, Choice>) -> Vec<Step> {
    let replace_ids: HashMap<&str, &str> = existing.iter().filter(|e| !e.1).map(|e| (e.0.as_str(), e.2.as_str())).collect();
    let mut used: HashSet<String> = taken.clone();
    used.extend(existing.iter().map(|e| e.0.clone()));
    names.iter().map(|n| match choices.get(n) {
        Some(Choice::Skip) => Step::Skip,
        Some(Choice::Replace) if replace_ids.contains_key(n.as_str()) => Step::Replace(replace_ids[n.as_str()].to_string()),
        _ => { let u = numbered_name(n, &used); used.insert(u.clone()); Step::Create(u) }
    }).collect()
}

/// The `FileNode/set` arguments giving node `id` new content (Bulwark replaceFileNodeBlob,
/// lib/jmap/client.ts:11178-11199): `modified: null` has the server stamp the change.
pub fn replace_args(acc: &str, id: &str, blob: &str) -> Value {
    json!({"accountId": acc, "update": { id: {"blobId": blob, "modified": null} }})
}

fn replace_reviewed_blob(c: &Client, acc: &str, id: &str, blob: &str, reviewed: &Value) -> Result<(), String> {
    let r = c.call(json!([["FileNode/get", {"accountId": acc, "ids": [id],
        "properties": ["id", "name", "parentId", "blobId", "modified"]}, "check"]]))?;
    if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
    let current = &r[0][1]["list"][0];
    if ["id", "name", "parentId", "blobId", "modified"].iter().any(|p| current[*p] != reviewed[*p]) {
        return Err("The existing file changed. Review it again before replacing it.".into());
    }
    let state = r[0][1]["state"].as_str().ok_or("The server did not return the current file state.")?;
    let mut args = replace_args(acc, id, blob);
    args["ifInState"] = json!(state);
    crate::files::node_set(c, acc, args)
}

pub fn replace_blob(c: &Client, acc: &str, id: &str, blob: &str) -> Result<(), String> {
    let r = c.call(json!([["FileNode/set", replace_args(acc, id, blob), "r"]]))?;
    if r[0][0] == "error" { return Err(crate::jmap::method_error(&r[0][1])); }
    if let Some(e) = r[0][1]["notUpdated"].get(id) { return Err(crate::jmap::set_error(e)); }
    Ok(())
}

/// The children of every folder of `acc` by (parent raw id, name, is a folder), for a merge.
pub type ChildIndex = HashMap<(String, String, bool), String>;

pub fn child_index(nodes: &[Value], acc: &str) -> ChildIndex {
    exact_last(nodes.iter().filter(|n| acc_of(n) == acc && !is_other(n))).into_iter()
        .filter_map(|n| Some(((n["parentId"].as_str().unwrap_or("").to_string(), nfc(n["name"].as_str()?), is_dir(n)), raw_id(n))))
        .collect()
}

/// The id of the child of `parent` (raw id, "" the root) named `name` of a kind.
pub fn child_named(ix: &ChildIndex, parent: &str, name: &str, dir: bool) -> Option<String> {
    ix.get(&(parent.to_string(), name.to_string(), dir)).cloned()
}

/// Files below a folder on disk (links not followed): what a skipped folder upload leaves out.
pub fn count_files(root: &std::path::Path) -> usize {
    let mut n = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() { continue; }
            if ft.is_dir() { stack.push(e.path()); } else { n += 1; }
        }
    }
    n
}

// ---------------------------------------------------------------- flows

/// An upload: files picked on disk, or a folder with everything in it.
pub enum Job {
    Files(Vec<PathBuf>),
    Folder(PathBuf),
}

/// A name on disk as the server stores it: macOS can hand out decomposed accents.
pub fn file_name(p: &std::path::Path, fallback: &str) -> String { p.file_name().map(|n| nfc(&n.to_string_lossy())).unwrap_or_else(|| fallback.into()) }

/// The names an upload puts right into the target folder (the files, or the folder's top), to
/// ask about with [`find_conflicts`] and [`Asking`].
pub fn incoming(job: &Job) -> Vec<Conflict> {
    match job {
        Job::Files(files) => files.iter().map(|f| Conflict { name: file_name(f, "file"), kind: Kind::File }).collect(),
        Job::Folder(root) => vec![Conflict { name: file_name(root, "Folder"), kind: Kind::Folder }],
    }
}

/// What an upload into folder `cwd` meets there, read from the files held in memory before the
/// upload runs off the UI thread.
pub struct UploadTarget {
    pub draft: bool,
    pub acc: String,
    pub parent: Option<String>,
    pub existing: Vec<(String, bool, String)>,
    pub taken: HashSet<String>,
    replacement_versions: HashMap<String, Value>,
    /// What is in the account already, for a folder merged into another (Replace).
    pub ix: ChildIndex,
}

pub fn upload_target(job: &Job, cwd: &str, choices: &HashMap<String, Choice>) -> Result<UploadTarget, String> {
    no_trash(cwd)?;
    let kids = crate::files::children(cwd);
    let (acc, parent) = crate::files::target(cwd);
    let ix = match job {
        Job::Folder(root) if choices.get(&file_name(root, "Folder")) == Some(&Choice::Replace) => crate::files::with_nodes(|n| child_index(n, &acc)),
        _ => ChildIndex::new(),
    };
    let replacement_versions = kids.iter().filter(|n| !is_dir(n) && n["name"].as_str().is_some_and(|name| choices.get(&nfc(name)) == Some(&Choice::Replace)))
        .map(|n| (raw_id(n), n.clone())).collect();
    Ok(UploadTarget { draft: crate::files::draft18(), acc, parent, existing: existing_entries(&kids), taken: taken_names(&kids), replacement_versions, ix })
}

/// Nothing is uploaded or created in the Trash view (Bulwark).
pub fn no_trash(cwd: &str) -> Result<(), String> {
    if cwd == crate::files::TRASH_LOC { Err("Nothing can be added to the trash.".into()) } else { Ok(()) }
}

fn report(done: usize, skipped: usize, failed: &[String]) -> String {
    let mut msg = match done { 1 => "Uploaded 1 file".to_string(), n => format!("Uploaded {n} files") };
    if skipped > 0 { msg.push_str(&format!("; {skipped} skipped")); }
    if let Some(f) = failed.first() { msg.push_str(&format!("; {} failed ({f})", failed.len())); }
    msg
}

/// Run an upload with the answers to its conflicts (blocking); returns the message to show and
/// whether something went wrong.
/// One file that fails is noted and the rest go on (D-M5-C06).
pub fn run_upload(c: &Client, t: &UploadTarget, job: Job, choices: &HashMap<String, Choice>) -> (String, bool) {
    let (draft, acc, parent, existing, taken, ix) = (t.draft, &t.acc, &t.parent, &t.existing, &t.taken, &t.ix);
    let (mut done, mut skipped, mut failed) = (0usize, 0usize, vec![]);
    let put = |path: &std::path::Path, name: &str| -> Result<String, String> {
        let t = crate::compose::mime_for(name);
        // streamed from the file, never read whole into memory
        c.upload_file_to(acc, path, t).map(|(blob, _)| blob)
    };
    let res: Result<(), String> = (|| {
        match job {
            Job::Files(files) => {
                let names: Vec<String> = files.iter().map(|f| file_name(f, "file")).collect();
                let mut replaced = HashSet::new();
                for ((f, name), step) in files.iter().zip(&names).zip(plan_file_uploads(&names, existing, taken, choices)) {
                    let r = match step {
                        Step::Skip => { skipped += 1; continue; }
                        Step::Replace(id) if replaced.insert(id.clone()) => put(f, name).and_then(|blob| {
                            let reviewed = t.replacement_versions.get(&id).ok_or("The existing file must be reviewed before replacing it.")?;
                            replace_reviewed_blob(c, acc, &id, &blob, reviewed)
                        }),
                        Step::Replace(_) => { skipped += 1; continue; }
                        Step::Create(new) => put(f, name).and_then(|blob| crate::files::create_in(c, draft, acc, parent.as_deref(), &new, Some((&blob, crate::compose::mime_for(name)))).map(|_| ())),
                    };
                    match r { Ok(()) => done += 1, Err(e) => failed.push(format!("{name}: {e}")) }
                }
            }
            Job::Folder(root) => {
                let top = file_name(&root, "Folder");
                let existing_dir = existing.iter().rfind(|e| e.1 && e.0 == top).map(|e| e.2.clone());
                let (top_id, merged) = match (choices.get(&top), existing_dir) {
                    (Some(Choice::Skip), _) => { skipped += count_files(&root); return Ok(()); }
                    (Some(Choice::Replace), Some(id)) => (id, true),
                    _ => (crate::files::create_in(c, draft, acc, parent.as_deref(), &numbered_name(&top, taken), None)?, false),
                };
                // breadth-first: each directory is there before what is inside it; a merged
                // folder reuses its subfolders and replaces files of the same name
                let mut queue = vec![(root.clone(), top_id, merged)];
                // two files on disk can have the same name in NFC: the second goes beside the first
                let mut replaced = HashSet::new();
                while let Some((dir, id, merged)) = queue.pop() {
                    let mut entries: Vec<_> = std::fs::read_dir(&dir).map_err(|e| e.to_string())?.filter_map(|e| e.ok()).collect();
                    entries.sort_by_key(|e| e.file_name());
                    for e in entries {
                        let name = nfc(&e.file_name().to_string_lossy());
                        let Ok(ft) = e.file_type() else { continue };
                        if ft.is_symlink() { continue; }
                        let there = |d: bool| if merged { child_named(ix, &id, &name, d) } else { None };
                        if ft.is_dir() {
                            match there(true).map(|x| Ok((x, true))).unwrap_or_else(|| crate::files::create_in(c, draft, acc, Some(&id), &name, None).map(|x| (x, false))) {
                                Ok((sub, m)) => queue.push((e.path(), sub, m)),
                                Err(err) => failed.push(format!("{name}: {err}")),
                            }
                        } else {
                            let t = crate::compose::mime_for(&name);
                            let r = put(&e.path(), &name).and_then(|blob| match there(false).filter(|old| replaced.insert(old.clone())) {
                                Some(old) => replace_blob(c, acc, &old, &blob),
                                None => crate::files::create_in(c, draft, acc, Some(&id), &name, Some((&blob, t))).map(|_| ()),
                            });
                            match r { Ok(()) => done += 1, Err(err) => failed.push(format!("{name}: {err}")) }
                        }
                    }
                }
            }
        }
        Ok(())
    })();
    match res { Err(e) => (format!("Upload failed: {e}"), true), Ok(()) => (report(done, skipped, &failed), !failed.is_empty()) }
}

/// A part file beside `target` that is not there yet: "<target>.part", then "<target>.1.part"…
/// An existing file of that name is never truncated or removed.
pub fn create_part(target: &std::path::Path) -> std::io::Result<(PathBuf, std::fs::File)> {
    create_named_part(target, "")
}

fn create_named_part(target: &std::path::Path, suffix: &str) -> std::io::Result<(PathBuf, std::fs::File)> {
    for i in 0..1000 {
        let mut p = target.as_os_str().to_owned();
        p.push(suffix);
        if i == 0 { p.push(".part"); } else { p.push(format!(".{i}.part")); }
        let p = PathBuf::from(p);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(f) => return Ok((p, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "no free name for the part file"))
}

/// Removes the part file unless the zip was moved into place (a failure, a cancel, a panic).
pub struct PartGuard { pub part: PathBuf, pub keep: bool }
impl Drop for PartGuard { fn drop(&mut self) { if !self.keep { let _ = std::fs::remove_file(&self.part); } } }

/// The Files window and worker share the exact part path created by this job. There is no scan
/// of the download directory. The lock orders an exit against creating or publishing the part.
#[derive(Default)]
pub struct ZipJob {
    cancel: AtomicBool,
    part: Mutex<Option<PathBuf>>,
}

impl ZipJob {
    pub fn cancel(&self) { self.cancel.store(true, Ordering::Relaxed); }
    pub fn cancelled(&self) -> bool { self.cancel.load(Ordering::Relaxed) }

    pub fn abandon(&self) {
        self.cancel();
        self.remove_part();
    }

    fn remove_part(&self) {
        let mut part = self.part.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(path) = part.as_ref() {
            // The worker's File is opened with delete sharing on Windows. If removal fails
            // while it is open, the worker's guard tries again after closing it.
            match std::fs::remove_file(path) {
                Ok(()) => *part = None,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => *part = None,
                Err(_) => {}
            }
        }
    }
}

struct ZipPart<'a>(&'a ZipJob);
impl Drop for ZipPart<'_> { fn drop(&mut self) { self.0.remove_part(); } }

/// Write the plan's zip to `target`: into a part file beside it first, moved over it only once
/// complete, so a cancel or a failure never leaves half a zip nor destroys a file the user
/// chose to replace.
pub fn save_zip(plan: &ZipPlan, target: &std::path::Path, job: &ZipJob,
    fetch: &mut dyn FnMut(&ZipFile, &mut dyn std::io::Write) -> Result<u64, String>,
    progress: &mut dyn FnMut(f32, &str)) -> Result<(), String> {
    let file = {
        let mut registered = job.part.lock().unwrap_or_else(|e| e.into_inner());
        if job.cancelled() { return Err(crate::zip::CANCELLED.into()); }
        let (part, file) = create_named_part(target, ".mdmail-zip").map_err(|e| format!("Could not create the file: {e}"))?;
        *registered = Some(part);
        file
    };
    let _guard = ZipPart(job);
    let out = write_zip(plan, std::io::BufWriter::with_capacity(1 << 20, file), &job.cancel, fetch, progress)?;
    let file = out.into_inner().map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    let mut registered = job.part.lock().unwrap_or_else(|e| e.into_inner());
    if job.cancelled() { return Err(crate::zip::CANCELLED.into()); }
    let part = registered.as_ref().ok_or(crate::zip::CANCELLED)?;
    std::fs::rename(part, target).map_err(|e| format!("Could not write the file: {e}"))?;
    *registered = None;
    Ok(())
}

/// Download a plan as one zip at `target`, streamed from the server as it is written (Bulwark
/// downloadZip); blocking. The message to show, and whether it is an error.
pub fn download_zip(c: &Client, plan: &ZipPlan, target: &std::path::Path, zip_name: &str, job: &ZipJob, progress: &mut dyn FnMut(f32, &str)) -> (String, bool) {
    let mut fetch = |f: &ZipFile, out: &mut dyn std::io::Write| c.download_to(&f.acc, &f.blob, &f.name, &f.mime, out);
    match save_zip(plan, target, job, &mut fetch, progress) {
        Ok(()) => (format!("Saved {zip_name}"), false),
        Err(_) if job.cancelled() => ("Download cancelled".into(), false),
        Err(e) => (format!("Couldn't download {zip_name}: {e}"), true),
    }
}

/// The selection's ZIP plan and filename, with the current folder name for a multi-selection.
pub fn zip_of(keys: &[String], folder: &str) -> Result<(ZipPlan, String), String> {
    let names: Vec<_> = keys.iter().filter_map(|id| crate::files::node(id))
        .filter_map(|node| node["name"].as_str().map(str::to_owned)).collect();
    if names.is_empty() { return Err("There is nothing to download.".into()); }
    let name = zip_name(&names, folder);
    let plan = crate::files::with_nodes(|n| plan_zip(n, keys));
    if let Some(p) = plan_problem(&plan) { return Err(format!("Couldn't download {name}: {p}")); }
    Ok((plan, name))
}

/// The naming rules for new nodes in account `acc`: a shared account may publish no rules of
/// its own, then the user's own files account's apply.
pub fn rules_for(c: &Client, acc: &str) -> Option<NameRules> {
    rules_from(&c.session["accounts"][acc]["accountCapabilities"][CAP])
        .or_else(|| rules_from(&c.session["accounts"][&c.account_for(CAP)]["accountCapabilities"][CAP]))
}

/// A new text file `typed` in folder `cwd`: (name, draft-18 shape, account, parent raw id). A name
/// the server would refuse is an error; a name taken in the folder gets a number, like an upload
/// kept beside another.
pub fn new_file_plan(c: &Client, cwd: &str, typed: &str) -> Result<(String, bool, String, Option<String>), String> {
    no_trash(cwd)?;
    let name = typed.trim().to_string();
    if name.is_empty() { return Err(String::new()); }
    let (acc, parent) = crate::files::target(cwd);
    if let Some(p) = name_problem(&name, rules_for(c, &acc).as_ref()) { return Err(problem_text(&p)); }
    let name = numbered_name(&name, &taken_names(&crate::files::children(cwd)));
    Ok((name, crate::files::draft18(), acc, parent))
}

/// Create the empty text file (Bulwark createFile: an empty text/plain blob, then the node).
pub fn create_new_file(c: &Client, draft: bool, acc: &str, parent: Option<&str>, name: &str) -> Result<String, String> {
    let (blob, _) = c.upload_to(acc, vec![], "text/plain")?;
    create_text_node(c, draft, acc, parent, name, &blob)
}

/// The node of a new text file, its blob uploaded already.
pub fn create_text_node(c: &Client, draft: bool, acc: &str, parent: Option<&str>, name: &str, blob: &str) -> Result<String, String> {
    crate::files::create_in(c, draft, acc, parent, name, Some((blob, "text/plain")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(id: &str, parent: Option<&str>, name: &str, dir: bool, size: u64) -> Value {
        let mut v = json!({"id": id, "parentId": parent, "name": name, "_key": id, "_acc": "A", "_shared": false, "size": size});
        if !dir { v["blobId"] = json!(format!("b-{id}")); v["type"] = json!("text/plain"); }
        v
    }

    #[test]
    fn numbered_names_follow_bulwark() {
        let used: HashSet<String> = ["a.txt", "a (1).txt", "Folder", ".env"].iter().map(|s| s.to_string()).collect();
        assert_eq!(numbered_name("a.txt", &used), "a (2).txt");
        assert_eq!(numbered_name("Folder", &used), "Folder (1)");
        assert_eq!(numbered_name(".env", &used), ".env (1)");
        assert_eq!(numbered_name("b.txt", &used), "b.txt");
        assert_eq!(default_new_file_name(), "new-file.txt");
    }

    #[test]
    fn decomposed_accents_meet_the_same_file() {
        // macOS hands out "u" + U+0308; the server may hold either form
        let on_disk = incoming(&Job::Files(vec![PathBuf::from("u\u{308}ber.txt")]));
        assert_eq!(on_disk[0].name, "\u{fc}ber.txt");
        for stored in ["\u{fc}ber.txt", "u\u{308}ber.txt"] {
            let kids = [n("f", None, stored, false, 1)];
            let existing = existing_entries(&kids);
            assert_eq!(find_conflicts(&on_disk, &existing), on_disk);
            let choices = HashMap::from([(on_disk[0].name.clone(), Choice::Replace)]);
            assert_eq!(plan_file_uploads(&[on_disk[0].name.clone()], &existing, &taken_names(&kids), &choices), [Step::Replace("f".into())]);
            assert_eq!(child_named(&child_index(&kids, "A"), "", "\u{fc}ber.txt", false).as_deref(), Some("f"));
        }
    }

    #[test]
    fn replace_takes_the_file_the_question_shows() {
        // an older server can hold both forms of one name, in any order
        let (exact, other) = (n("exact", None, "\u{fc}ber.txt", false, 1), n("other", None, "u\u{308}ber.txt", false, 2));
        let name = "\u{fc}ber.txt".to_string();
        for kids in [[exact.clone(), other.clone()], [other, exact]] {
            assert_eq!(met(&kids, &name, false).map(raw_id).as_deref(), Some("exact"));
            assert!(met(&kids, &name, true).is_none());
            let choices = HashMap::from([(name.clone(), Choice::Replace)]);
            assert_eq!(plan_file_uploads(std::slice::from_ref(&name), &existing_entries(&kids), &taken_names(&kids), &choices), [Step::Replace("exact".into())]);
            assert_eq!(child_named(&child_index(&kids, "A"), "", &name, false).as_deref(), Some("exact"));
        }
    }

    // macOS treats both names as one file, so they cannot stand side by side there
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_merged_folder_keeps_two_files_with_the_same_name_in_nfc() {
        let dir = scratch("twins");
        std::fs::write(dir.join("\u{fc}ber.txt"), b"one").unwrap();
        std::fs::write(dir.join("u\u{308}ber.txt"), b"two").unwrap();
        let top = file_name(&dir, "Folder");
        let sets = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let log = sets.clone();
        let c = Client::fake("https://mail.example.test", "A", &[CAP], move |calls| {
            if calls[0][0] == "blob/upload" { return Ok(vec![json!(["blob/upload", {"blobId": calls[0][1]["text"]}, "u"])]); }
            log.lock().unwrap().push(calls[0][1].clone());
            Ok(vec![json!(["FileNode/set", {"created": {"n": {"id": "new"}}}, "s"])])
        });
        let t = UploadTarget { draft: false, acc: "A".into(), parent: None, existing: vec![(top.clone(), true, "d".into())], taken: HashSet::from([top.clone()]),
            replacement_versions: HashMap::new(), ix: ChildIndex::from([(("d".into(), "\u{fc}ber.txt".into(), false), "f".into())]) };
        let said = run_upload(&c, &t, Job::Folder(dir.clone()), &HashMap::from([(top, Choice::Replace)]));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(said, ("Uploaded 2 files".to_string(), false));
        let sets = sets.lock().unwrap();
        assert_eq!(sets.len(), 2);
        let (old, new) = (&sets[0]["update"]["f"]["blobId"], &sets[1]["create"]["n"]["blobId"]);
        assert!(old.is_string() && new.is_string() && old != new, "{sets:?}");
        assert_eq!(sets[1]["onExists"], "rename");
    }

    #[test]
    fn server_name_rules() {
        assert_eq!(rules_from(&json!({})), None);
        assert_eq!(rules_from(&json!({"forbiddenNameChars": ""})), None);
        let r = rules_from(&json!({"forbiddenNameChars": "/\\:", "forbiddenNodeNames": ["con", ".."], "maxSizeFileNodeName": 10})).unwrap();
        assert_eq!(r.max_bytes, 10);
        assert_eq!(rules_from(&json!({"forbiddenNodeNames": ["x"]})).unwrap().max_bytes, 255);
        let r = Some(&r);
        assert_eq!(name_problem("a:b/c:", r), Some(NameProblem::Chars(": /".into())));
        assert_eq!(name_problem("a\u{7}b", r), Some(NameProblem::Control));
        assert_eq!(name_problem("CON.txt", r), Some(NameProblem::Reserved));
        assert_eq!(name_problem("Con", r), Some(NameProblem::Reserved));
        assert_eq!(name_problem("..", r), Some(NameProblem::Reserved));
        assert_eq!(name_problem("console", r), None);
        assert_eq!(name_problem("ü".repeat(6).as_str(), r), Some(NameProblem::TooLong));
        assert_eq!(name_problem("anything/", None), None);
        assert_eq!(new_file_error("  ", r), "");
        assert_eq!(new_file_error("con.txt", r), "This name is reserved on the server.");
        assert_eq!(new_file_error("a:b", r), "The server does not allow these characters in names: :");
    }

    #[test]
    fn zip_plan_keeps_shape_order_and_unique_paths() {
        let nodes = vec![
            n("d", None, "Taxes", true, 0), n("y", Some("d"), "2025", true, 0), n("r", Some("y"), "return.pdf", false, 100),
            n("e", Some("d"), "Empty", true, 0), n("s", Some("d"), "a/b.txt", false, 5), n("s2", Some("d"), "a_b.txt", false, 7),
            n("t", None, "top.txt", false, 3), n("t2", None, "Taxes", false, 1),
            json!({"id": "l", "parentId": "d", "name": "link", "@type": "Symlink", "_key": "l", "_acc": "A"}),
            json!({"id": "x", "parentId": "d", "name": "..", "_key": "x", "_acc": "A", "blobId": "bx", "size": 2}),
        ];
        let p = plan_zip(&nodes, &["d".into(), "t".into(), "t2".into(), "d".into()]);
        let paths: Vec<&str> = p.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["Taxes/2025/return.pdf", "Taxes/a_b.txt", "Taxes/a_b (1).txt", "Taxes/_", "top.txt", "Taxes (1)"]);
        assert_eq!(p.empty_folders, ["Taxes/Empty"]);
        assert_eq!(p.total_bytes, 100 + 5 + 7 + 2 + 3 + 1);
        assert_eq!(p.files[0].blob, "b-r");
        assert_eq!(p.files[0].acc, "A");
        assert_eq!(p.files[0].mime, "text/plain");
        assert_eq!(plan_problem(&p), None);
        assert_eq!(plan_problem(&ZipPlan::default()), Some("There is nothing to download."));
        assert_eq!(plan_problem(&ZipPlan { total_bytes: 5_000_000_000, files: p.files.clone(), ..Default::default() }), Some(crate::zip::TOO_BIG));
        assert_eq!(zip_name(&["Taxes".into()], "My files"), "Taxes.zip");
        assert_eq!(zip_name(&["a".into(), "b".into()], "Projects"), "Projects.zip");
        assert_eq!(zip_name(&["a".into(), "b".into()], ""), "Files.zip");
    }

    #[test]
    fn zip_is_streamed_and_cancel_stops_it() {
        let nodes = vec![n("d", None, "Docs", true, 0), n("a", Some("d"), "a.txt", false, 3), n("e", Some("d"), "Empty", true, 0)];
        let plan = plan_zip(&nodes, &["d".into()]);
        let cancel = AtomicBool::new(false);
        let mut seen = vec![];
        let mut fetch = |_: &ZipFile, w: &mut dyn std::io::Write| { w.write_all(b"abc").map_err(|e| e.to_string())?; Ok(3) };
        let out = write_zip(&plan, Vec::new(), &cancel, &mut fetch, &mut |p, cur| seen.push((p, cur.to_string()))).unwrap();
        assert_eq!(&out[out.len() - 22..out.len() - 18], &0x0605_4b50u32.to_le_bytes());
        // two entries: the empty folder and the file
        assert_eq!(u16::from_le_bytes([out[out.len() - 12], out[out.len() - 11]]), 2);
        assert_eq!(seen.first().unwrap().1, "Docs/a.txt");
        assert_eq!(seen.last().unwrap().0, 1.0);
        cancel.store(true, Ordering::Relaxed);
        let r = write_zip(&plan, Vec::new(), &cancel, &mut fetch, &mut |_, _| {});
        assert_eq!(r.err().as_deref(), Some(crate::zip::CANCELLED));
    }

    #[test]
    fn conflicts_are_same_kind_once_each() {
        let existing = vec![("a.txt".to_string(), false, "1".to_string()), ("Docs".to_string(), true, "2".to_string()), ("b".to_string(), true, "3".to_string())];
        let inc = |n: &str, k| Conflict { name: n.into(), kind: k };
        let got = find_conflicts(&[inc("a.txt", Kind::File), inc("a.txt", Kind::File), inc("b", Kind::File), inc("Docs", Kind::Folder), inc("new", Kind::File)], &existing);
        assert_eq!(got, [inc("a.txt", Kind::File), inc("Docs", Kind::Folder)]);
        let children = vec![n("1", None, "a.txt", false, 1), json!({"id": "l", "name": "link", "@type": "Symlink", "_key": "l", "_acc": "A"})];
        assert_eq!(existing_entries(&children), [("a.txt".to_string(), false, "1".to_string())]);
    }

    #[test]
    fn questions_in_turn_and_apply_to_all() {
        let c = |n: &str| Conflict { name: n.into(), kind: Kind::File };
        let mut a = Asking::new(vec![c("x"), c("y"), c("z")]);
        assert_eq!(a.current().map(|(c, left)| (c.name.clone(), left)), Some(("x".into(), 3)));
        a.answer(Choice::Skip, false);
        assert_eq!(a.current().map(|q| q.1), Some(2));
        a.answer(Choice::Replace, true);
        assert!(a.done());
        assert_eq!(a.choices.get("x"), Some(&Choice::Skip));
        assert_eq!(a.choices.get("y"), Some(&Choice::Replace));
        assert_eq!(a.choices.get("z"), Some(&Choice::Replace));
        assert_eq!(Choice::parse("keep"), Some(Choice::Keep));
        assert_eq!(Choice::parse(""), None);
    }

    #[test]
    fn upload_steps_follow_the_choices() {
        let existing = vec![("a.txt".to_string(), false, "id-a".to_string()), ("b.txt".to_string(), false, "id-b".to_string()),
            ("c.txt".to_string(), false, "id-c".to_string()), ("Docs".to_string(), true, "id-d".to_string())];
        let choices: HashMap<String, Choice> = [("a.txt".to_string(), Choice::Replace), ("b.txt".to_string(), Choice::Keep), ("c.txt".to_string(), Choice::Skip)].into();
        let names: Vec<String> = ["a.txt", "b.txt", "c.txt", "new.txt", "new.txt", "Docs"].iter().map(|s| s.to_string()).collect();
        assert_eq!(plan_file_uploads(&names, &existing, &HashSet::new(), &choices), [
            Step::Replace("id-a".into()), Step::Create("b (1).txt".into()), Step::Skip,
            Step::Create("new.txt".into()), Step::Create("new (1).txt".into()), Step::Create("Docs (1)".into()),
        ]);
        // a symlink's name is taken too, though it is never a conflict
        let taken = taken_names(&[json!({"id": "l", "name": "link.txt", "@type": "Symlink", "_key": "l", "_acc": "A"})]);
        assert_eq!(plan_file_uploads(&["link.txt".to_string()], &[], &taken, &HashMap::new()), [Step::Create("link (1).txt".into())]);
    }

    #[test]
    fn replace_and_create_request_shapes() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let s2 = seen.clone();
        let c = Client::fake("https://mail.example.test", "A", &[CAP], move |calls| {
            s2.lock().unwrap_or_else(|e| e.into_inner()).push(calls.clone());
            let m = &calls[0];
            Ok(vec![match m[0].as_str() {
                Some("FileNode/set") if m[1].get("update").is_some() => json!(["FileNode/set", {"updated": {"n1": null}}, "r"]),
                _ => json!(["FileNode/set", {"created": {"n": {"id": "new1"}}}, "s"]),
            }])
        });
        replace_blob(&c, "A", "n1", "blob9").unwrap();
        assert_eq!(create_text_node(&c, false, "A", Some("p1"), "new-file.txt", "blob0").unwrap(), "new1");
        create_text_node(&c, true, "A", None, "x.txt", "blob1").unwrap();
        let seen = seen.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(seen[0], json!([["FileNode/set", {"accountId": "A", "update": {"n1": {"blobId": "blob9", "modified": null}}}, "r"]]));
        assert_eq!(seen[1][0][1], json!({"accountId": "A", "onExists": "rename", "create": {"n": {"parentId": "p1", "name": "new-file.txt", "blobId": "blob0", "type": "text/plain"}}}));
        assert_eq!(seen[2][0][1]["create"]["n"], json!({"@type": "File", "parentId": null, "name": "x.txt", "blobId": "blob1", "mediaType": "text/plain"}));
    }

    #[test]
    fn a_refused_replace_is_an_error() {
        let c = Client::fake("https://mail.example.test", "A", &[CAP], |_| Ok(vec![json!(["FileNode/set", {"notUpdated": {"n1": {"type": "forbidden", "description": "No"}}}, "r"])]));
        assert!(replace_blob(&c, "A", "n1", "b").is_err());
    }

    #[test]
    fn merge_finds_children_by_kind() {
        let nodes = vec![n("d", None, "Docs", true, 0), n("s", Some("d"), "Sub", true, 0), n("f", Some("d"), "Sub", false, 1), n("g", None, "Sub", true, 0)];
        let ix = child_index(&nodes, "A");
        assert_eq!(child_named(&ix, "d", "Sub", true).as_deref(), Some("s"));
        assert_eq!(child_named(&ix, "d", "Sub", false).as_deref(), Some("f"));
        assert_eq!(child_named(&ix, "", "Sub", true).as_deref(), Some("g"));
        assert!(child_named(&child_index(&nodes, "B"), "d", "Sub", true).is_none());
    }

    #[test]
    fn zip_segments_never_vanish() {
        for bad in ["", ".", "..", "...", " .", ". .", "  "] { assert_eq!(zip_segment(bad), "_", "{bad:?}"); }
        assert_eq!(zip_segment("a/b\\c"), "a_b_c");
        assert_eq!(zip_segment("a\u{7}b"), "a_b");
        assert_eq!(zip_segment("notes."), "notes.");
        assert_eq!(zip_segment(".env"), ".env");
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mdmail-files-x-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A fetch that writes each file's bytes in small pieces, as a download stream does.
    fn chunked(data: &HashMap<String, Vec<u8>>) -> impl FnMut(&ZipFile, &mut dyn std::io::Write) -> Result<u64, String> + '_ {
        move |f, w| {
            let b = &data[&f.blob];
            for c in b.chunks(997) { w.write_all(c).map_err(|e| e.to_string())?; }
            Ok(b.len() as u64)
        }
    }

    /// The files of a zip (its folder entries left out), read back the way an unzip tool does.
    fn unzipped(z: &[u8]) -> Vec<(String, Vec<u8>)> {
        crate::zip::tests::read_back(z).into_iter().filter(|(name, _)| !name.ends_with('/')).collect()
    }

    #[test]
    fn streamed_zip_reads_back_as_files() {
        let nodes = vec![n("d", None, "Docs", true, 0), n("a", Some("d"), "a.txt", false, 40_000), n("e", Some("d"), "Empty", true, 0), n("t", None, "top.bin", false, 5)];
        let plan = plan_zip(&nodes, &["d".into(), "t".into()]);
        let data: HashMap<String, Vec<u8>> = [("b-a".to_string(), (0..40_000u32).map(|i| (i % 253) as u8).collect()), ("b-t".to_string(), b"12345".to_vec())].into();
        let out = write_zip(&plan, Vec::new(), &AtomicBool::new(false), &mut chunked(&data), &mut |_, _| {}).unwrap();
        let files = unzipped(&out);
        let got: Vec<(&str, &[u8])> = files.iter().map(|f| (f.0.as_str(), f.1.as_slice())).collect();
        assert_eq!(got, [("Docs/a.txt", data["b-a"].as_slice()), ("top.bin", data["b-t"].as_slice())]);
    }

    #[test]
    fn a_cancel_in_the_middle_of_a_file_stops_the_zip() {
        let nodes = vec![n("a", None, "a.bin", false, 50_000), n("b", None, "b.bin", false, 1)];
        let plan = plan_zip(&nodes, &["a".into(), "b".into()]);
        let cancel = AtomicBool::new(false);
        let mut pieces = 0;
        let mut fetched = vec![];
        let mut fetch = |f: &ZipFile, w: &mut dyn std::io::Write| {
            fetched.push(f.path.clone());
            for c in vec![7u8; 50_000].chunks(1000) {
                pieces += 1;
                if pieces == 3 { cancel.store(true, Ordering::Relaxed); }
                w.write_all(c).map_err(|e| e.to_string())?;
            }
            Ok(50_000)
        };
        let r = write_zip(&plan, Vec::new(), &cancel, &mut fetch, &mut |_, _| {});
        assert!(r.err().is_some_and(|e| e.contains(crate::zip::CANCELLED)));
        assert_eq!(pieces, 3, "the stream stops at the first write after the cancel");
        assert_eq!(fetched, ["a.bin"], "no later file is fetched");
    }

    #[test]
    fn a_zip_lands_only_when_complete_and_never_clobbers_a_part_file() {
        let dir = scratch("save");
        let target = dir.join("Docs.zip");
        // someone else's file where the part file would go: kept as it is
        let foreign = dir.join("Docs.zip.mdmail-zip.part");
        std::fs::write(&foreign, b"not ours").unwrap();
        let nodes = vec![n("a", None, "a.txt", false, 3)];
        let plan = plan_zip(&nodes, &["a".into()]);
        let data: HashMap<String, Vec<u8>> = [("b-a".to_string(), b"abc".to_vec())].into();
        save_zip(&plan, &target, &ZipJob::default(), &mut chunked(&data), &mut |_, _| {}).unwrap();
        let files = unzipped(&std::fs::read(&target).unwrap());
        assert_eq!(files[0].1, b"abc");
        assert_eq!(std::fs::read(&foreign).unwrap(), b"not ours");
        let owned = dir.join("Docs.zip.mdmail-zip.1.part");
        assert!(!owned.exists(), "our part file became the zip");
        // a failure half way: the old zip stays, no part file of ours is left
        let mut failing = |_: &ZipFile, w: &mut dyn std::io::Write| { w.write_all(b"partial").map_err(|e| e.to_string())?; Err("Download failed (500)".to_string()) };
        let r = save_zip(&plan, &target, &ZipJob::default(), &mut failing, &mut |_, _| {});
        assert_eq!(r.err().as_deref(), Some("Download failed (500)"));
        assert_eq!(unzipped(&std::fs::read(&target).unwrap())[0].1, b"abc");
        assert!(!owned.exists());
        // a cancel before it starts leaves nothing either
        let job = ZipJob::default();
        job.cancel();
        let r = save_zip(&plan, &dir.join("New.zip"), &job, &mut chunked(&data), &mut |_, _| {});
        assert!(r.is_err());
        assert!(!dir.join("New.zip").exists() && !dir.join("New.zip.mdmail-zip.part").exists());
        let job = ZipJob::default();
        let mut exiting = |_: &ZipFile, w: &mut dyn std::io::Write| {
            assert!(owned.exists());
            job.abandon();
            w.write_all(b"abc").map_err(|e| e.to_string())?;
            Ok(3)
        };
        assert!(save_zip(&plan, &target, &job, &mut exiting, &mut |_, _| {}).is_err());
        assert!(!owned.exists());
        assert_eq!(std::fs::read(&foreign).unwrap(), b"not ours");
        assert_eq!(unzipped(&std::fs::read(&target).unwrap())[0].1, b"abc");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_skipped_folder_counts_its_files() {
        let dir = scratch("count");
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        for f in ["x.txt", "a/y.txt", "a/b/z.txt"] { std::fs::write(dir.join(f), b"1").unwrap(); }
        assert_eq!(count_files(&dir), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zip_download_streams_blobs_through_the_client() {
        let c = Client::fake("https://mail.example.test", "A", &[CAP], |calls| {
            assert_eq!(calls[0][0], "blob/download");
            Ok(vec![json!(["blob/download", {"text": format!("data of {}", calls[0][1]["blobId"].as_str().unwrap())}, "d"])])
        });
        let mut out = vec![];
        let n = c.download_to("A", "b-1", "a.txt", "text/plain", &mut out).unwrap();
        assert_eq!((n, out.as_slice()), (11, &b"data of b-1"[..]));
    }
}
