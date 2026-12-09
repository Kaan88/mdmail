//! Stalwart administration (feature: entering an admin API key enables a separate Admin tab).
//! Stalwart 1.0 exposes management objects over JMAP (capability `urn:stalwart:jmap`,
//! types prefixed `x:`), authorised with `Authorization: Bearer <api key or token>`.
use serde_json::{json, Value};

/// One row of an admin table: an object id and up to four display columns.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdminRow {
    pub id: String,
    pub c1: String,
    pub c2: String,
    pub c3: String,
    pub c4: String,
}

/// A loaded admin page: column titles, rows, overview tiles (label, value) and a note.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdminPage {
    pub cols: Vec<String>,
    pub rows: Vec<AdminRow>,
    pub tiles: Vec<(String, String)>,
    pub note: String,
}

const CAP: &str = "urn:stalwart:jmap";

const SECRET: &str = "stalwart-admin-key";

/// The session the key is read and written for: (server base, account state key).
static SESSION: std::sync::Mutex<Option<(String, String, String)>> = std::sync::Mutex::new(None);

fn session() -> Option<(String, String, String)> { SESSION.lock().unwrap_or_else(|e| e.into_inner()).clone() }

/// The signed-in session (None: signed out). The key is kept for one server and account: it is
/// never sent to the server another session points at.
pub fn bind_session(c: Option<&crate::jmap::Client>) {
    *SESSION.lock().unwrap_or_else(|e| e.into_inner()) = c.map(|c| (c.base.clone(), c.state_key(), c.login_key().to_owned()));
}

/// The key kept for this server and account, if any. An older bare key (no session with it) is
/// dropped: nobody knows which server it was entered for, so it is asked for again.
pub fn key_in(b: &dyn crate::secrets::Backend, profile: &str, base: &str, account: &str) -> Option<String> {
    match key_status_in(b, profile, base, account) { KeyStatus::Present(k) => Some(k), _ => None }
}

/// What the keystore holds for a session's server and account.
#[derive(Debug, PartialEq)]
pub enum KeyStatus {
    Present(String),
    /// Nothing is stored (never entered, removed, or this is another computer: the key is not synced).
    Absent,
    /// A key is stored, but for a different server or account than this session's.
    OtherServer,
}

pub fn key_status_in(b: &dyn crate::secrets::Backend, profile: &str, base: &str, account: &str) -> KeyStatus {
    let Some(text) = b.read_checked(&crate::secrets::target(profile, SECRET)).ok().flatten() else { return KeyStatus::Absent };
    let Some(v) = serde_json::from_str::<Value>(&text).ok().filter(|v| v["key"].is_string()) else {
        b.remove(&crate::secrets::target(profile, SECRET));
        return KeyStatus::Absent;
    };
    if v["base"] != base || v["account"] != account { return KeyStatus::OtherServer; }
    match v["key"].as_str().unwrap_or("") { "" => KeyStatus::Absent, k => KeyStatus::Present(k.to_string()) }
}

/// The key state of the signed-in session (Absent when signed out).
pub fn status() -> KeyStatus {
    let Some((base, account, login)) = session() else { return KeyStatus::Absent };
    scoped_profile(&login).map(|scope| key_status_in(crate::secrets::store(), &scope, &base, &account)).unwrap_or(KeyStatus::Absent)
}

/// The admin API answered 401: the key is wrong.
pub const KEY_REJECTED: &str = "The admin API key was rejected.";
/// The admin API answered 403: the key may not do that.
pub const KEY_NO_PERMISSION: &str = "This key lacks the permission for that.";
/// No key is kept for this server: the start of the message (`missing_key`).
pub const KEY_MISSING: &str = "Add a Stalwart admin API key in ";

/// The message for a missing key, naming where it is entered.
pub fn missing_key() -> String { format!("{KEY_MISSING}{}.", crate::settings::admin_key_place()) }

/// An error about the key (rejected, not allowed, missing): the page offers the key's place.
pub fn key_error(e: &str) -> bool {
    let e = e.trim();
    e == KEY_REJECTED || e == KEY_NO_PERMISSION || e == crate::jmap::NO_PERMISSION || e.starts_with(KEY_MISSING)
}

/// Why Admin is missing from the rail, for the Settings "Stalwart admin" section ("" with a key).
pub fn hidden_note(status: &KeyStatus) -> &'static str {
    match status {
        KeyStatus::Present(_) => "",
        KeyStatus::OtherServer => " Admin is hidden: the key stored here was entered for a different server or account. Enter the key for this one to replace it.",
        KeyStatus::Absent => " Admin is hidden until a key is entered. The key stays on this computer and is not synced: enter it again on each computer.",
    }
}

/// Keep `k` for this server and account (empty: remove it).
pub fn set_key_in(b: &dyn crate::secrets::Backend, profile: &str, k: &str, base: &str, account: &str) {
    if k.trim().is_empty() { b.remove(&crate::secrets::target(profile, SECRET)); return; }
    let v = json!({"key": k.trim(), "base": base, "account": account});
    crate::secrets::save(b, profile, SECRET, &v.to_string());
}

/// The key for the signed-in session ("" when none).
pub fn key() -> String {
    let Some((base, account, login)) = session() else { return String::new() };
    scoped_profile(&login).and_then(|scope| key_in(crate::secrets::store(), &scope, &base, &account)).unwrap_or_default()
}

/// The key for `c`'s server and account only.
pub fn key_for(c: &crate::jmap::Client) -> String {
    scoped_profile(c.login_key()).and_then(|scope| key_in(crate::secrets::store(), &scope, &c.base, &c.state_key())).unwrap_or_default()
}

/// Empty removes it (also when signed out); otherwise it is kept for the signed-in session.
pub fn set_key(k: &str) {
    let Some((base, account, login)) = session() else { return };
    if let Some(scope) = scoped_profile(&login) { set_key_in(crate::secrets::store(), &scope, k, &base, &account); }
}

fn scoped_profile(login: &str) -> Option<String> {
    let profile = crate::profile::current();
    let namespace = crate::login_store::profile_namespace(profile, &crate::config_dir()).ok()?;
    Some(format!("{profile}/profile-{namespace}/accounts-v6/{login}"))
}

pub fn clear_saved_key(login: &str) -> bool {
    let backend: &dyn crate::secrets::Backend = crate::secrets::store();
    let Some(scope) = scoped_profile(login) else { return false; };
    let target = crate::secrets::target(&scope, SECRET);
    backend.remove(&target);
    backend.read_checked(&target).is_ok_and(|key| key.is_none())
}

pub struct Admin {
    http: reqwest::blocking::Client,
    api: String,
    key: String,
    account: Option<String>,
    /// The raw objects of the last `list`, for picking columns when the known ones are empty.
    last: std::cell::RefCell<Vec<Value>>,
}

/// What a call refused for want of an Enterprise licence answers (Stalwart 1.2.4
/// `assert_enterprise_object`: Metric, Trace and ArchivedItem without a valid licence).
pub const LICENCE_REFUSED: &str = "This needs a Stalwart Enterprise licence, and the server has no valid one.";

/// A method error as the admin pages say it: Stalwart's refusal of an Enterprise object
/// (`forbidden`, "only available in the Enterprise edition") is [`LICENCE_REFUSED`], not a
/// missing permission.
pub fn admin_error(err: &Value) -> String {
    let d = err["description"].as_str().unwrap_or("").to_ascii_lowercase();
    if err["type"] == "forbidden" && (d.contains("enterprise edition") || d.contains("license.stalw.art") || d.contains("enterprise licen")) {
        return LICENCE_REFUSED.into();
    }
    crate::jmap::method_error(err)
}

impl Admin {
    pub fn new(c: &crate::jmap::Client) -> Option<Admin> {
        let key = key_for(c);
        if key.is_empty() { return None; }
        let api = c.session["apiUrl"].as_str().map(|a| if a.starts_with('/') {
            format!("{}{}", c.base.splitn(4, '/').take(3).collect::<Vec<_>>().join("/"), a)
        } else { a.to_string() })?;
        Some(Admin {
            http: reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(30)).redirect(reqwest::redirect::Policy::none()).build().ok()?,
            api, key, account: c.session["primaryAccounts"][CAP].as_str().map(String::from),
            last: Default::default(),
        })
    }

    pub fn call(&self, method: &str, mut args: Value) -> Result<Value, String> {
        if let (Some(a), Some(o)) = (&self.account, args.as_object_mut()) { o.entry("accountId").or_insert(json!(a)); }
        let body = json!({"using": ["urn:ietf:params:jmap:core", CAP], "methodCalls": [[method, args, "a"]]});
        let r = crate::redirect::send(&self.api, false, |u| self.http.post(u).bearer_auth(&self.key).json(&body))?;
        match r.status().as_u16() {
            401 => return Err(KEY_REJECTED.into()),
            403 => return Err(KEY_NO_PERMISSION.into()),
            s if s >= 400 => return Err(format!("Admin request failed ({s}).")),
            _ => {}
        }
        let v: Value = r.json().map_err(|e| e.to_string())?;
        let res = v["methodResponses"][0].clone();
        if res[0] == "error" { return Err(admin_error(&res[1])); }
        Ok(res[1].clone())
    }

    /// query + get of an x: type.
    pub fn list(&self, ty: &str, limit: usize, sort: Option<Value>) -> Result<(usize, Vec<Value>), String> {
        let r = self.list_inner(ty, limit, sort)?;
        *self.last.borrow_mut() = r.1.clone();
        Ok(r)
    }

    fn list_inner(&self, ty: &str, limit: usize, sort: Option<Value>) -> Result<(usize, Vec<Value>), String> {
        let mut q = json!({"limit": limit, "calculateTotal": true});
        if let Some(s) = sort { q["sort"] = s; }
        let r = self.call(&format!("x:{ty}/query"), q)?;
        let total = r["total"].as_u64().unwrap_or(0) as usize;
        let ids = r["ids"].clone();
        if ids.as_array().is_none_or(|a| a.is_empty()) { return Ok((total, vec![])); }
        let g = self.call(&format!("x:{ty}/get"), json!({"ids": ids}))?;
        Ok((total, g["list"].as_array().cloned().unwrap_or_default()))
    }
}

fn row(id: &str, c: [String; 4]) -> AdminRow {
    let [c1, c2, c3, c4] = c.map(|x| clean_cell(&x));
    AdminRow { id: id.into(), c1, c2, c3, c4 }
}

/// The most of a server's text a cell or a result line shows.
pub const CELL_MAX: usize = 200;

/// Server text made safe to draw on one line: control characters (line breaks, tabs, escapes)
/// become spaces, invisible format characters (bidi overrides and isolates, zero-width marks,
/// the BOM) are dropped so a log line or a name cannot reorder or hide what is around it, and
/// it is cut to [`CELL_MAX`] characters.
pub fn clean_cell(t: &str) -> String {
    let format = |c: char| matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}');
    let mut out: String = t.chars().filter(|c| !format(*c)).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if out.chars().count() > CELL_MAX {
        out = out.chars().take(CELL_MAX - 1).collect::<String>();
        out.push('\u{2026}');
    }
    out
}

/// ISO timestamps in local time, e.g. "15 Nov 2026 13:38" (or "1:38 PM" with timeFormat 12h).
fn when(v: &Value) -> String {
    let f = if crate::settings::h12() { "%d %b %Y %-I:%M %p" } else { "%d %b %Y %H:%M" };
    v.as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|d| d.with_timezone(&chrono::Local).format(f).to_string())
        .unwrap_or_else(|| s(v))
}

/// An account's disk quota: Stalwart 1.2.x keeps it in `quotas.maxDiskQuota` (bytes, 0 or absent
/// for none); older servers have a plain `quota`.
fn quota_text(x: &Value) -> String {
    let q = x["quotas"].get("maxDiskQuota").filter(|v| !v.is_null()).unwrap_or(&x["quota"]);
    match q.as_u64().or_else(|| q.as_str().and_then(|t| t.parse().ok())) {
        Some(0) => String::new(),
        Some(n) => crate::human_size(n),
        None => s(q),
    }
}

fn s(v: &Value) -> String {
    match v { Value::String(x) => x.clone(), Value::Null => String::new(), x => x.to_string() }
}

//// Sub-pages of a section (the WebUI's nested navigation), first = default.
pub fn subs(section: &str) -> &'static [(&'static str, &'static str)] {
    match section {
        "tasks" => &[("scheduled", "Scheduled"), ("failed", "Failed"), ("index", "Index queue")],
        "cluster" => &[("nodes", "Nodes"), ("roles", "Roles")],
        _ => &[],
    }
}

/// The sub-page to show for `section`: `current` when it belongs to the section, else the first.
pub fn pick_sub(section: &str, current: &str) -> String {
    let sl = subs(section);
    if sl.iter().any(|(k, _)| *k == current) { current.to_string() } else { sl.first().map(|(k, _)| k.to_string()).unwrap_or_default() }
}

/// Fetch an admin section (accounts, domains, queue, logs, reports, tasks, cluster, actions; anything
/// else gives the overview tiles) with its sub-page (see `pick_sub`). Blocking: call off the UI thread.
pub fn fetch_section(c: &crate::jmap::Client, section: &str, sub: &str) -> Result<AdminPage, String> {
    let a = Admin::new(c).ok_or_else(missing_key)?;
    let mut note = String::new();
    let mut raw: Option<Vec<Value>> = None;
    let res: Result<(Vec<String>, Vec<AdminRow>, Vec<(String, String)>), String> = (|| {
        Ok(match section {
            "accounts" => {
                let doms: std::collections::HashMap<String, String> = a.list("Domain", 500, None).map(|(_, d)| d.iter()
                    .filter_map(|x| Some((x["id"].as_str()?.to_string(), x["name"].as_str()?.to_string()))).collect()).unwrap_or_default();
                let (_, l) = a.list("Account", 500, None)?;
                let l: Vec<Value> = l.into_iter().map(|mut x| {
                    let d = x["domainId"].as_str().and_then(|i| doms.get(i)).cloned().unwrap_or_default();
                    if !d.is_empty() { x["domainId"] = json!(d.clone()); x["name"] = json!(format!("{}@{d}", x["name"].as_str().unwrap_or(""))); }
                    x
                }).collect();
                (vec!["Name".into(), "Domain".into(), "Type".into(), "Quota".into()],
                 l.iter().map(|x| row(x["id"].as_str().unwrap_or(""), [s(&x["name"]), s(&x["domainId"]), s(&x["@type"]), quota_text(x)])).collect(), vec![])
            }
            "domains" => {
                let (_, l) = a.list("Domain", 500, None)?;
                (vec!["Domain".into(), "Description".into(), "".into(), "".into()],
                 l.iter().map(|x| row(x["id"].as_str().unwrap_or(""), [s(&x["name"]), s(&x["description"]), String::new(), String::new()])).collect(), vec![])
            }
            "queue" => {
                let (_, l) = a.list("QueuedMessage", 500, None)?;
                (vec!["Recipients".into(), "From".into(), "Next retry".into(), "Size".into()],
                 l.iter().map(|x| {
                     let rc = x["recipients"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default();
                     row(x["id"].as_str().unwrap_or(""), [rc, s(&x["returnPath"]), when(&x["nextRetry"]), crate::human_size(x["size"].as_u64().unwrap_or(0))])
                 }).collect(), vec![])
            }
            "logs" => {
                let (_, l) = a.list("Log", 200, Some(json!([{"property": "timestamp", "isAscending": false}])))
                    .or_else(|_| a.list("Log", 200, None))
                    .map_err(|e| if e.contains("serverUnavailable") || e.contains("unavailable") {
                        "Logs are not available: the server has no log store configured (Settings → Telemetry → Logging in Stalwart).".to_string()
                    } else { e })?;
                (vec!["Time".into(), "Level".into(), "Event".into(), "Details".into()],
                 l.iter().map(|x| row(x["id"].as_str().unwrap_or(""), [when(&x["timestamp"]), s(&x["level"]), s(&x["event"]), s(&x["details"])])).collect(), vec![])
            }
            "reports" => {
                let (_, l) = a.list("DmarcExternalReport", 200, None)?;
                (vec!["Reporter".into(), "Received".into(), "Period".into(), "Expires".into()],
                 l.iter().map(|x| row(x["id"].as_str().unwrap_or(""), [
                     s(&x["from"]), when(&x["receivedAt"]),
                     format!("{} – {}", when(&x["report"]["dateRangeStart"]), when(&x["report"]["dateRangeEnd"])),
                     when(&x["expiresAt"]),
                 ])).collect(), vec![])
            }
            // Tasks: x:Task ("Scheduled"), its "Failed" view (filter status = Failed) and
            // x:IndexQueueStatus, as in Stalwart's WebUI navigation (Management → Tasks).
            "tasks" if sub == "index" => {
                note = "Search index processing per account and index.".into();
                let (_, l) = a.list("IndexQueueStatus", 500, None)?;
                (vec!["Index".into(), "Partition".into(), "Queued (updates / deletions)".into(), "Status".into()],
                 l.iter().map(|x| row(x["id"].as_str().unwrap_or(""), index_row(x))).collect(), vec![])
            }
            "tasks" => {
                let failed = sub == "failed";
                note = if failed { "Background tasks that failed permanently and need operator action." } else { "Background tasks scheduled for execution, soonest first." }.into();
                let mut q = json!({"limit": 500, "calculateTotal": true});
                if failed { q["filter"] = json!({"status": "Failed"}); } else { q["sort"] = json!([{"property": "due", "isAscending": true}]); }
                let r = a.call("x:Task/query", q)?;
                let ids = r["ids"].clone();
                let l = if ids.as_array().is_none_or(|v| v.is_empty()) { vec![] } else {
                    a.call("x:Task/get", json!({"ids": ids}))?["list"].as_array().cloned().unwrap_or_default()
                };
                raw = Some(l.clone());
                (vec!["Task type".into(), "Due".into(), "Status".into(), "Details".into()],
                 l.iter().map(|x| row(x["id"].as_str().unwrap_or(""), task_row(x))).collect(), vec![])
            }
            // Cluster: x:ClusterNode (Management → Cluster) and x:ClusterRole (Settings → Cluster → Roles);
            // the x:Coordinator singleton tells whether clustering is on.
            "cluster" if sub == "roles" => {
                note = "Cluster node roles with their enabled tasks and listeners.".into();
                let (_, l) = a.list("ClusterRole", 500, None)?;
                (vec!["Name".into(), "Description".into(), "Tasks".into(), "Listeners".into()],
                 l.iter().map(|x| row(x["id"].as_str().unwrap_or(""), [s(&x["name"]), s(&x["description"]), group_summary(&x["tasks"]), group_summary(&x["listeners"])])).collect(), vec![])
            }
            "cluster" => {
                let coord = a.call("x:Coordinator/get", json!({"ids": ["singleton"]})).ok()
                    .and_then(|r| r["list"][0]["@type"].as_str().map(String::from));
                note = match coord.as_deref() {
                    Some("Disabled") => "Coordinator: disabled (this server runs as a single node).".into(),
                    Some(t) => format!("Coordinator: {}. Nodes with their last lease renewal and status.", coordinator_label(t)),
                    None => "Nodes in the cluster with their last lease renewal and status.".into(),
                };
                let r = a.call("x:ClusterNode/query", json!({"limit": 500, "sort": [{"property": "nodeId", "isAscending": true}]}))?;
                let ids = r["ids"].clone();
                let l = if ids.as_array().is_none_or(|v| v.is_empty()) { vec![] } else {
                    a.call("x:ClusterNode/get", json!({"ids": ids}))?["list"].as_array().cloned().unwrap_or_default()
                };
                (vec!["Node ID".into(), "Hostname".into(), "Last renewal".into(), "Status".into()],
                 l.iter().map(|x| row(x["id"].as_str().unwrap_or(""), node_row(x))).collect(), vec![])
            }
            "actions" => {
                let p = actions_page();
                note = p.note;
                (p.cols, p.rows, vec![])
            }
            _ => {
                let mut tiles = vec![];
                for (label, ty) in [("Domains", "Domain"), ("Accounts", "Account"), ("Queued messages", "QueuedMessage"), ("DMARC reports", "DmarcExternalReport")] {
                    let n = a.call(&format!("x:{ty}/query"), json!({"limit": 0, "calculateTotal": true}))
                        .map(|r| r["total"].as_u64().map(|n| n.to_string()).unwrap_or_else(|| "?".into()))
                        .unwrap_or_else(|e| format!("— ({e})"));
                    tiles.push((label.to_string(), n));
                }
                (vec![], vec![], tiles)
            }
        })
    })();
    let (cols, rows, tiles) = res?;
    // the known columns came out empty: pick them from what the server actually returned
    let (cols, rows) = if !rows.is_empty() && rows.iter().all(|r| r.c1.is_empty() && r.c2.is_empty()) {
        auto_columns(&raw.unwrap_or_else(|| a.last.take()))
    } else { (cols, rows) };
    Ok(AdminPage { cols, rows, tiles, note })
}

// ---------------------------------------------------------------- tasks, cluster

const TASK_TYPES: &[(&str, &str)] = &[
    ("CalendarAlarmEmail", "Calendar alarm e-mail"),
    ("CalendarAlarmNotification", "Calendar alarm notification"),
    ("CalendarItipMessage", "Calendar iTIP message"),
    ("MergeThreads", "Merge email threads"),
    ("DmarcReport", "Send DMARC report"),
    ("TlsReport", "Send TLS report"),
    ("RestoreArchivedItem", "Restore archived item"),
    ("DestroyAccount", "Destroy account"),
    ("AccountMaintenance", "Account maintenance"),
    ("TenantMaintenance", "Tenant maintenance"),
    ("StoreMaintenance", "Store maintenance"),
    ("SpamFilterMaintenance", "Spam filter maintenance"),
    ("AcmeRenewal", "ACME certificate renewal"),
    ("DkimManagement", "DKIM key rotation"),
    ("DnsManagement", "DNS management"),
    ("ShareRevokeCleanup", "Revoked share cleanup"),
    ("DmarcReportWindow", "Build DMARC aggregate reports"),
    ("TlsReportWindow", "Build TLS aggregate reports"),
    ("ExternalPublicKeyMaintenance", "External public key maintenance"),
    ("BlobRecode", "Recode stored blobs"),
];

fn label_of(table: &[(&str, &'static str)], k: &str) -> String {
    table.iter().find(|(n, _)| *n == k).map(|(_, l)| l.to_string()).unwrap_or_else(|| k.to_string())
}

/// "Group: Name" -> (group, name).
pub fn split_label(label: &str) -> (&str, &str) {
    label.split_once(':').map(|(g, n)| (g.trim(), n.trim())).filter(|(g, _)| !g.is_empty()).unwrap_or(("Other", label))
}

/// A task row: type, due, status, details (x:Task and its x:TaskStatus variant).
pub fn task_row(x: &Value) -> [String; 4] {
    let st = &x["status"];
    let kind = st["@type"].as_str().unwrap_or("");
    let due = if x["due"].is_string() { when(&x["due"]) } else if st["due"].is_string() { when(&st["due"]) } else { String::new() };
    let (status, details) = match kind {
        "Pending" => ("Pending".to_string(), String::new()),
        "Retry" => (format!("Retry #{}", st["attemptNumber"].as_u64().unwrap_or(1)), s(&st["failureReason"])),
        "Stalled" => ("Stalled".to_string(), s(&st["failureReason"])),
        "Failed" => ("Failed".into(), format!("After {} attempts: {}", st["failedAttemptNumber"].as_u64().unwrap_or(0), s(&st["failureReason"]))),
        k => (k.to_string(), String::new()),
    };
    let mut ty = label_of(TASK_TYPES, x["@type"].as_str().unwrap_or(""));
    // name what the task works on when the server says so
    for k in ["domain", "accountId", "tenantId"] {
        if let Some(v) = x[k].as_str() { ty = format!("{ty} · {v}"); break; }
    }
    [ty, due, status, details]
}

fn index_row(x: &Value) -> [String; 4] {
    let idx = match x["index"].as_str().unwrap_or("") { "telemetry" => "Telemetry", "email" => "Email", "calendar" => "Calendar", "contacts" => "Contacts", "file" => "File", o => o }.to_string();
    let st = match x["status"]["@type"].as_str() {
        Some("Failed") => format!("Failed {}", s(&x["status"]["reason"])).trim().to_string(),
        Some(o) => o.to_string(),
        None => "Running".to_string(),
    };
    [idx, s(&x["partition"]), format!("{} / {}", x["queuedUpdates"].as_u64().unwrap_or(0), x["queuedDeletions"].as_u64().unwrap_or(0)), st]
}

fn node_row(x: &Value) -> [String; 4] {
    let st = match x["status"].as_str().unwrap_or("") { "active" => "Active", "stale" => "Stale", "inactive" => "Inactive", o => o }.to_string();
    [s(&x["nodeId"]), s(&x["hostname"]), when(&x["lastRenewal"]), st]
}

fn coordinator_label(t: &str) -> &str {
    match t { "Default" => "in-memory store", "Kafka" => "Kafka", "Nats" => "NATS", "Zenoh" => "Eclipse Zenoh", "Redis" => "Redis", "RedisCluster" => "Redis Cluster", "RedisSentinel" => "Redis Sentinel", o => o }
}

/// "a, b, c +3" for a group object of booleans (role tasks/listeners).
fn group_summary(v: &Value) -> String {
    let Some(o) = v.as_object() else { return s(v) };
    let on: Vec<&str> = o.iter().filter(|(k, x)| k.as_str() != "@type" && x.as_bool() == Some(true)).map(|(k, _)| k.as_str()).collect();
    if on.is_empty() { return o.get("@type").map(s).unwrap_or_default(); }
    let mut t = on.iter().take(3).copied().collect::<Vec<_>>().join(", ");
    if on.len() > 3 { t.push_str(&format!(" +{}", on.len() - 3)); }
    t
}

// ---------------------------------------------------------------- actions (x:Action)

/// x:Action variants (Stalwart schema): name, label "Group: Name", description shown when confirming.
pub const ACTIONS: &[(&str, &str, &str)] = &[
    ("ReloadSettings", "Reload: Server settings", "Rebuilds the configuration from the stored settings and applies it to the running server."),
    ("ReloadTlsCertificates", "Reload: TLS certificates", "Reloads all TLS certificates."),
    ("ReloadLookupStores", "Reload: Lookup stores", "Reloads the lookup stores."),
    ("ReloadBlockedIps", "Reload: Blocked IPs list", "Reloads the list of blocked IP addresses."),
    ("UpdateApps", "Application Management: Update applications", "Downloads and installs the latest bundled web applications."),
    ("TroubleshootDmarc", "DMARC: Troubleshooting", "Runs the SPF, DKIM, ARC and DMARC checks for a message as if it arrived from the given client."),
    ("ClassifySpam", "Spam Filter: Classify a message", "Runs the spam filter on a message and shows its score and tags."),
    ("InvalidateCaches", "Cache: Invalidate all caches", "Clears every server cache."),
    ("InvalidateNegativeCaches", "Cache: Invalidate negative caches", "Clears the caches of failed lookups."),
    ("PauseMtaQueue", "MTA: Pause queue processing", "Stops delivering queued messages until the queue is resumed."),
    ("ResumeMtaQueue", "MTA: Resume queue processing", "Resumes delivering queued messages."),
];

/// The Actions page: every action with its group and whether it asks for input (nothing is
/// read from the server: the list is the schema's).
pub fn actions_page() -> AdminPage {
    AdminPage {
        cols: vec!["Action".into(), "Group".into(), "Input".into(), "".into()],
        rows: ACTIONS.iter().map(|(k, label, _)| {
            let (g, n) = split_label(label);
            let how = if form_fields(k).is_empty() { "" } else { "Asks for input" };
            row(k, [n.to_string(), g.to_string(), how.to_string(), String::new()])
        }).collect(),
        tiles: vec![],
        note: "Server management actions (x:Action). Each one asks before it runs.".into(),
    }
}

/// The admin's management pages (the sidebar's second group): id and label.
pub const SECTIONS: [(&str, &str); 8] = [
    ("accounts", "Accounts"), ("domains", "Domains"), ("queue", "Delivery queue"), ("reports", "DMARC reports"),
    ("logs", "Logs"), ("tasks", "Tasks"), ("cluster", "Cluster"), ("actions", "Actions"),
];

/// The admin sidebar's groups, as Bulwark 1.22.2's `lib/admin/admin-nav.ts` has them: a heading
/// ("" for the top group, which has none) and its pages. "dashboard" is the Overview cards,
/// "monitoring" the dashboard's metric pages (`dashboard::TABS` after Overview), the rest are
/// [`SECTIONS`].
pub const GROUPS: [(&str, &[&str]); 4] = [
    ("", &["dashboard"]),
    ("Server", &["accounts", "domains", "queue", "reports", "cluster"]),
    ("Operations", &["tasks", "actions"]),
    ("System", &["monitoring", "logs"]),
];

/// A sidebar page's description line (Bulwark's `AdminPageHeader`) and the extra words its search
/// finds it by (Bulwark's `AdminSectionDef.keywords`).
pub fn page_info(id: &str) -> (&'static str, &'static str) {
    match id {
        "dashboard" => ("The server at a glance: mail flow, queue, storage and security over the period.", "overview summary stats home"),
        "accounts" => ("The server's accounts, groups and lists, with their addresses and quotas.", "users principals people individuals groups lists mailboxes quota"),
        "domains" => ("The mail domains this server receives for.", "dns dkim mx domain names"),
        "queue" => ("Messages waiting to be delivered, and why each one is waiting.", "outbound outgoing delivery retries stuck smtp queued"),
        "reports" => ("DMARC reports other servers sent about mail from your domains.", "dmarc tls-rpt arf aggregate reports authentication"),
        "cluster" => ("The servers of this cluster and what each one does.", "nodes roles servers peers"),
        "tasks" => ("Scheduled and failed background tasks, and the search index queue.", "jobs background scheduled failed index queue"),
        "actions" => ("Server maintenance actions. Each one asks before it runs.", "maintenance reload restart troubleshoot purge reindex dns check"),
        "monitoring" => ("Metrics recorded by the server, over the period picked.", "metrics charts graphs network delivery security message authentication encryption performance storage search index task manager cache telemetry"),
        "logs" => ("The server's recent log lines.", "log lines events errors tracing history"),
        _ => ("", ""),
    }
}

/// Input fields of an action with a form: (property, label, kind: text | multiline | set | bool).
pub fn form_fields(action: &str) -> &'static [(&'static str, &'static str, &'static str)] {
    match action {
        "TroubleshootDmarc" => &[
            ("remoteIp", "Remote IP address", "text"), ("ehloDomain", "EHLO domain", "text"),
            ("mailFrom", "MAIL FROM address", "text"), ("rcptTo", "RCPT TO addresses (comma separated)", "set"),
            ("spfEhloDomain", "SPF EHLO domain", "text"), ("spfMailFromDomain", "SPF MAIL FROM domain", "text"),
            ("message", "Message (raw, optional)", "multiline"),
        ],
        "ClassifySpam" => &[
            ("remoteIp", "Remote IP address", "text"), ("ehloDomain", "EHLO domain", "text"),
            ("authenticatedAs", "Authenticated as (optional)", "text"), ("isTls", "Connection uses TLS", "bool"),
            ("mailFrom", "MAIL FROM address", "text"), ("rcptTo", "RCPT TO addresses (comma separated)", "set"),
            ("message", "Raw message", "multiline"),
        ],
        _ => &[],
    }
}

/// Nullable string properties: an empty field is sent as null.
const NULLABLE: &[&str] = &["mailFrom", "message", "authenticatedAs"];

/// The x:Action/set create payload for an action and its form values.
pub fn action_payload(action: &str, values: &std::collections::HashMap<String, String>) -> Value {
    let mut p = serde_json::Map::new();
    p.insert("@type".into(), json!(action));
    for (k, _, kind) in form_fields(action) {
        let v = values.get(*k).map(|v| v.trim()).unwrap_or("");
        let val = match *kind {
            "bool" => json!(v == "true"),
            "set" => Value::Object(v.split([',', ';', ' ']).map(str::trim).filter(|x| !x.is_empty()).map(|x| (x.to_string(), json!(true))).collect()),
            _ if v.is_empty() => { if NULLABLE.contains(k) && !(action == "ClassifySpam" && *k == "message") { Value::Null } else { continue } }
            "multiline" => json!(v.replace("\r\n", "\n").replace('\n', "\r\n")),
            _ => json!(v),
        };
        p.insert(k.to_string(), val);
    }
    Value::Object(p)
}

/// Flatten an action result into (key, value) lines.
pub fn flatten(prefix: &str, v: &Value, out: &mut Vec<(String, String)>) {
    match v {
        Value::Object(o) => {
            if o.is_empty() && !prefix.is_empty() { out.push((prefix.to_string(), "—".into())); }
            for (k, x) in o {
                if prefix.is_empty() && matches!(k.as_str(), "id" | "@type" | "message") { continue; }
                let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                // sets come as {"value": true}
                if let Value::Object(m) = x {
                    if !m.is_empty() && m.values().all(|b| b == &Value::Bool(true)) {
                        out.push((key, m.keys().cloned().collect::<Vec<_>>().join(", ")));
                        continue;
                    }
                }
                flatten(&key, x, out);
            }
        }
        Value::Array(a) => {
            if a.is_empty() { out.push((prefix.to_string(), "—".into())); }
            for (i, x) in a.iter().enumerate() { flatten(&format!("{prefix}[{}]", i + 1), x, out); }
        }
        x => out.push((prefix.to_string(), s(x))),
    }
}

/// Run an action with its form values (x:Action/set create) and return its result lines.
/// Blocking: call off the UI thread.
pub fn execute_action(c: &crate::jmap::Client, id: &str, values: &std::collections::HashMap<String, String>) -> Result<Vec<(String, String)>, String> {
    let payload = action_payload(id, values);
    Admin::new(c).ok_or("No admin key".to_string())
        .and_then(|a| a.call("x:Action/set", json!({"create": {"action-0": payload}})))
        .and_then(|r| action_result(&r))
}

/// Lines of an x:Action/set answer, or its error.
pub fn action_result(r: &Value) -> Result<Vec<(String, String)>, String> {
    if let Some(e) = r["notCreated"]["action-0"].as_object() {
        return Err(clean_cell(&e.get("description").and_then(|d| d.as_str()).map(String::from)
            .unwrap_or_else(|| e.get("type").map(s).unwrap_or_else(|| "unknown error".into()))));
    }
    let mut out = vec![];
    flatten("", &r["created"]["action-0"], &mut out);
    out.retain(|(k, _)| !k.is_empty());
    Ok(out.into_iter().map(|(k, v)| (clean_cell(&k), clean_cell(&v))).collect())
}

/// Delete a queued message (cancels delivery). Blocking: call off the UI thread.
pub fn delete_queued(c: &crate::jmap::Client, id: &str) -> Result<(), String> {
    Admin::new(c).ok_or("No admin key".to_string()).and_then(|a| a.call("x:QueuedMessage/set", json!({"destroy": [id]}))).map(|_| ())
}

// ---------------------------------------------------------------- details

/// The ids a row's details are read under: `dns:<domain id>` (Domains) and `queue:<message id>`
/// (Queue).
pub fn details_id(section: &str, id: &str) -> Option<String> {
    match section { "domains" => Some(format!("dns:{id}")), "queue" => Some(format!("queue:{id}")), _ => None }
}

/// The details dialog's title.
pub fn details_title(id: &str) -> &'static str {
    if id.starts_with("dns:") { "DNS records" } else if id.starts_with("queue:") { "Delivery details" } else { "" }
}

/// The records of a BIND zone file (Stalwart's computed `dnsZoneFile` of an x:Domain,
/// `stalwart/crates/jmap/src/registry/get.rs:425-432@v1.2.4`): each as ("TYPE name", value).
/// Comments, directives and blank lines are left out.
pub fn zone_records(zone: &str) -> Vec<(String, String)> {
    // a record over several lines (a long TXT such as an RSA DKIM key: `name IN TXT (`, its
    // quoted chunks, `)`; dns-update's bind serializer) is folded into one first
    let mut logical: Vec<String> = vec![];
    let mut open: Option<String> = None;
    for l in zone.lines().map(str::trim) {
        if let Some(acc) = open.as_mut() {
            acc.push(' ');
            acc.push_str(l);
            if l.contains(')') { logical.extend(open.take()); }
            continue;
        }
        if l.is_empty() || l.starts_with(';') || l.starts_with('$') { continue; }
        if l.contains('(') && !l.contains(')') { open = Some(l.to_string()); } else { logical.push(l.to_string()); }
    }
    logical.extend(open);
    logical.iter().map(|l| {
        let t: Vec<&str> = l.split_whitespace().filter(|x| *x != "(" && *x != ")").collect();
        match t.iter().position(|x| x.eq_ignore_ascii_case("IN")) {
            Some(i) if i >= 1 && i + 2 < t.len() => {
                let ty = t[i + 1].to_uppercase();
                let raw = t[i + 2..].join(" ");
                let value = if ty == "TXT" { join_chunks(&raw) } else { raw };
                (format!("{ty} {}", t[0].trim_end_matches('.')), value)
            }
            _ => (String::new(), t.join(" ")),
        }
    }).collect()
}

/// A TXT value's quoted chunks joined into one quoted string (`"a" "b"` is `"ab"`).
fn join_chunks(raw: &str) -> String {
    let mut out = String::new();
    let (mut inq, mut esc, mut any) = (false, false, false);
    for ch in raw.chars() {
        if inq {
            if esc { out.push(ch); esc = false; }
            else if ch == '\\' { out.push(ch); esc = true; }
            else if ch == '"' { inq = false; }
            else { out.push(ch); }
        } else if ch == '"' { inq = true; any = true; }
    }
    if any { format!("\"{out}\"") } else { raw.to_string() }
}

/// Why a queued message is waiting or failed, per recipient (x:QueuedMessage `recipients`,
/// `stalwart/crates/registry/src/schema/structs.rs:5672-5728, 1457-1471@v1.2.4`).
pub fn queue_details(x: &Value) -> Vec<(String, String)> {
    let mut out = vec![("From".to_string(), s(&x["returnPath"]))];
    if !x["nextRetry"].is_null() { out.push(("Next retry".into(), when(&x["nextRetry"]))); }
    let Some(rc) = x["recipients"].as_object() else { return out };
    for (addr, r) in rc {
        let st = &r["status"];
        let kind = st["@type"].as_str().unwrap_or("");
        // the server's answer first: it says why
        let mut parts: Vec<String> = vec![];
        let code = [s(&st["responseCode"]), s(&st["responseEnhanced"])].into_iter().filter(|c| !c.is_empty()).collect::<Vec<_>>().join(" ");
        if !code.is_empty() { parts.push(code); }
        for k in ["responseMessage", "errorMessage"] { if let Some(m) = st[k].as_str().filter(|m| !m.is_empty()) { parts.push(m.to_string()); } }
        if let Some(t) = st["errorType"].as_str() { parts.push(error_type(t).to_string()); }
        if let Some(h) = st["responseHostname"].as_str().filter(|h| !h.is_empty()) { parts.push(format!("from {h}")); }
        if let Some(c) = st["errorCommand"].as_str().filter(|c| !c.is_empty()) { parts.push(format!("after {c}")); }
        let head = match kind {
            "Scheduled" => "Waiting to be delivered",
            "Completed" => "Delivered",
            "TemporaryFailure" => "Temporary failure, will retry",
            "PermanentFailure" => "Failed permanently",
            other => other,
        };
        out.push((addr.clone(), std::iter::once(head.to_string()).chain(parts).collect::<Vec<_>>().join(" · ")));
        let tries = r["retryCount"].as_u64().unwrap_or(0);
        if tries > 0 && kind == "TemporaryFailure" {
            out.push((String::new(), format!("{tries} attempt{} so far · next {}", if tries == 1 { "" } else { "s" }, when(&r["retryDue"]))));
        }
    }
    out
}

fn error_type(t: &str) -> &str {
    match t {
        "dnsError" => "DNS error", "unexpectedResponse" => "Refused by the receiving server", "connectionError" => "Connection error",
        "tlsError" => "TLS error", "daneError" => "DANE error", "mtaStsError" => "MTA-STS error", "rateLimited" => "Rate limited",
        "concurrencyLimited" => "Too many connections", "io" => "I/O error", "encryptionError" => "Encryption error", other => other,
    }
}

/// Read a row's details (see [`details_id`]). Blocking: call off the UI thread.
pub fn fetch_details(c: &crate::jmap::Client, id: &str) -> Result<Vec<(String, String)>, String> {
    let a = Admin::new(c).ok_or_else(missing_key)?;
    if let Some(d) = id.strip_prefix("dns:") {
        let r = a.call("x:Domain/get", json!({"ids": [d], "properties": ["name", "dnsZoneFile"]}))?;
        let zone = r["list"][0]["dnsZoneFile"].as_str().ok_or("The server did not send the DNS records for this domain.")?;
        let recs = zone_records(zone);
        if recs.is_empty() { return Err("The server has no DNS records for this domain.".into()); }
        Ok(recs)
    } else if let Some(q) = id.strip_prefix("queue:") {
        let r = a.call("x:QueuedMessage/get", json!({"ids": [q]}))?;
        let x = r["list"].get(0).filter(|x| x.is_object()).ok_or("That message is no longer in the queue.")?;
        Ok(queue_details(x))
    } else { Err("Nothing to show.".into()) }
}

/// A details value as display lines of at most `width` characters: broken at spaces where it
/// can, inside a long word (a DKIM key) where it must, each cleaned for drawing ([`clean_cell`]).
pub fn wrap_value(v: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let mut out: Vec<String> = vec![];
    let mut cur = String::new();
    for word in v.split(' ') {
        let mut w: Vec<char> = word.chars().collect();
        loop {
            let used = cur.chars().count();
            let room = if used == 0 { width } else { width.saturating_sub(used + 1) };
            if w.len() <= room {
                if used > 0 { cur.push(' '); }
                cur.extend(w.iter());
                break;
            }
            // the word starts a line of its own, and is cut only when no line holds it
            if used > 0 { out.push(std::mem::take(&mut cur)); continue; }
            cur.extend(w.drain(..width));
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() || out.is_empty() { out.push(cur); }
    out.iter().map(|l| clean_cell(l)).collect()
}

/// The text a details dialog's Copy puts on the clipboard, one line each.
pub fn details_text(lines: &[(String, String)]) -> String {
    lines.iter().map(|(k, v)| if k.is_empty() { v.clone() } else { format!("{k}\t{v}") }).collect::<Vec<_>>().join("\n")
}

fn short(v: &Value) -> String {
    let t = match v {
        Value::String(x) => x.clone(),
        Value::Null => String::new(),
        Value::Object(o) => o.iter().filter(|(_, x)| !x.is_object() && !x.is_array()).map(|(k, x)| format!("{k}: {}", s(x))).take(3).collect::<Vec<_>>().join(", "),
        Value::Array(a) => a.iter().map(s).take(3).collect::<Vec<_>>().join(", "),
        x => x.to_string(),
    };
    t.chars().take(120).collect()
}

/// Columns picked from what the server actually returns (first four informative fields).
fn auto_columns(list: &[Value]) -> (Vec<String>, Vec<AdminRow>) {
    let Some(first) = list.first().and_then(|v| v.as_object()) else { return (vec![], vec![]) };
    let keys: Vec<String> = first.iter()
        .filter(|(k, v)| k.as_str() != "id" && !short(v).is_empty())
        .map(|(k, _)| k.clone()).take(4).collect();
    let mut cols = keys.clone();
    while cols.len() < 4 { cols.push(String::new()); }
    let rows = list.iter().map(|x| {
        let c: Vec<String> = (0..4).map(|i| keys.get(i).map(|k| short(&x[k])).unwrap_or_default()).collect();
        row(x["id"].as_str().unwrap_or(""), [c[0].clone(), c[1].clone(), c[2].clone(), c[3].clone()])
    }).collect();
    (cols, rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_admin_key_goes_only_to_the_server_and_account_it_was_entered_for() {
        let b = crate::secrets::testkit::Fake::default();
        let (base, acct) = ("https://mail.example.test", "https://mail.example.test\nann@example.test\na");
        set_key_in(&b, "default", " adm-1 ", base, acct);
        assert_eq!(key_in(&b, "default", base, acct).as_deref(), Some("adm-1"));
        // another server, or another account on it: no key
        assert_eq!(key_in(&b, "default", "https://other.example.test", acct), None);
        assert_eq!(key_in(&b, "default", base, "https://mail.example.test\nbob@example.test\nb"), None);
        // and it is still there for its own
        assert_eq!(key_in(&b, "default", base, acct).as_deref(), Some("adm-1"));
        // an older bare key is dropped: nobody knows which server it was for
        assert!(crate::secrets::save(&b, "default", SECRET, "bare-key"));
        assert_eq!(key_in(&b, "default", base, acct), None);
        assert_eq!(crate::secrets::load(&b, "default", SECRET), None);
        // empty removes it
        set_key_in(&b, "default", "adm-2", base, acct);
        set_key_in(&b, "default", "", base, acct);
        assert_eq!(crate::secrets::load(&b, "default", SECRET), None);
    }

    #[test]
    fn the_key_state_tells_a_missing_key_from_one_for_another_server() {
        let b = crate::secrets::testkit::Fake::default();
        let (base, acct) = ("https://mail.example.test", "https://mail.example.test\nann@example.test\na");
        assert_eq!(key_status_in(&b, "default", base, acct), KeyStatus::Absent);
        set_key_in(&b, "default", "adm-1", base, acct);
        assert_eq!(key_status_in(&b, "default", base, acct), KeyStatus::Present("adm-1".into()));
        assert_eq!(key_status_in(&b, "default", "https://other.example.test", acct), KeyStatus::OtherServer);
        assert!(hidden_note(&KeyStatus::OtherServer).contains("different server") && hidden_note(&KeyStatus::Absent).contains("not synced"));
    }

    #[test]
    fn server_text_is_cleaned_and_cut() {
        assert_eq!(clean_cell("a\nb\tc\u{1b}[31m"), "a b c [31m");
        // a right-to-left override cannot turn a name around, a zero-width space hides nothing
        assert_eq!(clean_cell("evil\u{202E}gpj.exe\u{200B}"), "evilgpj.exe");
        let c = clean_cell(&"x".repeat(5000));
        assert_eq!(c.chars().count(), CELL_MAX);
        assert!(c.ends_with('\u{2026}'));
        // every row of a page goes through it
        let r = row("1", ["a\u{2066}b".into(), "y".repeat(300), String::new(), "ok".into()]);
        assert_eq!(r.c1, "ab");
        assert_eq!(r.c2.chars().count(), CELL_MAX);
        // and an action's answer
        let l = action_result(&json!({"created": {"action-0": {"note": "line1\nline2"}}})).unwrap();
        assert_eq!(l, vec![("note".to_string(), "line1 line2".to_string())]);
    }

    #[test]
    fn task_rows() {
        let t = json!({"id": "a", "@type": "StoreMaintenance", "due": "2026-11-16T10:00:00Z", "status": {"@type": "Pending", "due": "2026-11-16T10:00:00Z"}});
        let r = task_row(&t);
        assert_eq!(r[0], "Store maintenance");
        assert!(!r[1].is_empty());
        assert_eq!(r[2], "Pending");
        let f = json!({"@type": "DkimManagement", "domain": "x.org", "status": {"@type": "Failed", "failedAttemptNumber": 3, "failureReason": "boom"}});
        let r = task_row(&f);
        assert_eq!(r[0], "DKIM key rotation · x.org");
        assert_eq!(r[2], "Failed");
        assert_eq!(r[3], "After 3 attempts: boom");
        let rt = task_row(&json!({"@type": "X", "status": {"@type": "Retry", "attemptNumber": 2, "failureReason": "dns"}}));
        assert_eq!((rt[0].as_str(), rt[2].as_str(), rt[3].as_str()), ("X", "Retry #2", "dns"));
    }

    #[test]
    fn nodes_and_roles() {
        let r = node_row(&json!({"nodeId": 1, "hostname": "mx1", "status": "stale"}));
        assert_eq!((r[0].as_str(), r[1].as_str(), r[3].as_str()), ("1", "mx1", "Stale"));
        assert_eq!(group_summary(&json!({"a": true, "b": false, "c": true})), "a, c");
        assert_eq!(group_summary(&json!({"@type": "All"})), "All");
        assert_eq!(group_summary(&json!({"a": true, "b": true, "c": true, "d": true, "e": true})), "a, b, c +2");
    }

    #[test]
    fn actions() {
        assert_eq!(ACTIONS.len(), 11);
        assert_eq!(split_label("Reload: TLS certificates"), ("Reload", "TLS certificates"));
        assert_eq!(split_label("Plain"), ("Other", "Plain"));
        let p = action_payload("InvalidateCaches", &Default::default());
        assert_eq!(p, json!({"@type": "InvalidateCaches"}));
        let mut v = std::collections::HashMap::new();
        v.insert("remoteIp".to_string(), " 1.2.3.4 ".to_string());
        v.insert("rcptTo".to_string(), "a@x.org, b@x.org".to_string());
        v.insert("message".to_string(), "A\nB".to_string());
        let p = action_payload("TroubleshootDmarc", &v);
        assert_eq!(p["remoteIp"], "1.2.3.4");
        assert_eq!(p["rcptTo"], json!({"a@x.org": true, "b@x.org": true}));
        assert_eq!(p["message"], "A\r\nB");
        assert_eq!(p["mailFrom"], Value::Null);
        assert!(p.get("ehloDomain").is_none());
        let s = action_payload("ClassifySpam", &[("isTls".to_string(), "true".to_string())].into_iter().collect());
        assert_eq!(s["isTls"], true);
        assert!(s.get("message").is_none());
    }

    #[test]
    fn action_results() {
        let ok = json!({"created": {"action-0": {"id": "1", "warnings": {"licence expired": true}, "score": 5.5, "tags": {"BAYES": {"score": 1}}}}});
        let l = action_result(&ok).unwrap();
        assert!(l.contains(&("warnings".to_string(), "licence expired".to_string())));
        assert!(l.contains(&("score".to_string(), "5.5".to_string())));
        assert!(l.contains(&("tags.BAYES.score".to_string(), "1".to_string())));
        assert!(!l.iter().any(|(k, _)| k == "id"));
        let bad = json!({"notCreated": {"action-0": {"type": "forbidden", "description": "No"}}});
        assert_eq!(action_result(&bad), Err("No".to_string()));
        assert_eq!(action_result(&json!({"created": {"action-0": {"id": "1"}}})), Ok(vec![]));
    }

    #[test]
    fn dns_records_from_the_zone_file() {
        let zone = "; zone for example.test\n$ORIGIN example.test.\n\nexample.test. 3600 IN MX 10 mail.example.test.\n_dmarc.example.test. IN TXT \"v=DMARC1; p=reject\"\nodd line\n";
        assert_eq!(zone_records(zone), vec![
            ("MX example.test".to_string(), "10 mail.example.test.".to_string()),
            ("TXT _dmarc.example.test".to_string(), "\"v=DMARC1; p=reject\"".to_string()),
            (String::new(), "odd line".to_string()),
        ]);
        // an RSA DKIM key as dns-update's bind serializer writes it: over several lines
        let dkim = "202612r._domainkey.example.test. 3600 IN TXT (\n    \"v=DKIM1; k=rsa; p=MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAu5\"\n    \"Xk2QnB7r9yZ1pZq0IDAQAB\"\n)\nexample.test. IN A 192.0.2.1\n";
        assert_eq!(zone_records(dkim), vec![
            ("TXT 202612r._domainkey.example.test".to_string(), "\"v=DKIM1; k=rsa; p=MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAu5Xk2QnB7r9yZ1pZq0IDAQAB\"".to_string()),
            ("A example.test".to_string(), "192.0.2.1".to_string()),
        ]);
        assert_eq!(details_id("domains", "d1").as_deref(), Some("dns:d1"));
        assert_eq!(details_id("queue", "q1").as_deref(), Some("queue:q1"));
        assert_eq!(details_id("accounts", "a"), None);
        assert_eq!(details_title("dns:d1"), "DNS records");
        assert_eq!(wrap_value("ab cd efghijklmnop", 8), vec!["ab cd", "efghijkl", "mnop"]);
        assert_eq!(wrap_value("", 6), vec![""]);
        assert!(wrap_value(&"x".repeat(500), 90).iter().all(|l| l.chars().count() <= 90));
        assert_eq!(details_text(&[("MX a".into(), "10 b".into()), (String::new(), "x".into())]), "MX a\t10 b\nx");
    }

    #[test]
    fn why_a_queued_message_failed() {
        let x = json!({"returnPath": "me@example.test", "nextRetry": null, "recipients": {
            "bob@example.org": {"retryCount": 3, "retryDue": "2026-12-09T10:00:00Z", "status": {"@type": "TemporaryFailure",
                "errorType": "unexpectedResponse", "responseCode": 451, "responseEnhanced": "4.7.1", "responseMessage": "Greylisted", "responseHostname": "mx.example.org", "errorCommand": "RCPT TO"}},
            "eve@example.org": {"retryCount": 0, "status": {"@type": "PermanentFailure", "errorType": "dnsError", "errorMessage": "no MX"}},
            "amy@example.org": {"retryCount": 0, "status": {"@type": "Scheduled"}},
        }});
        let d = queue_details(&x);
        assert_eq!(d[0], ("From".to_string(), "me@example.test".to_string()));
        let line = |a: &str| d.iter().find(|(k, _)| k == a).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(line("bob@example.org"), "Temporary failure, will retry · 451 4.7.1 · Greylisted · Refused by the receiving server · from mx.example.org · after RCPT TO");
        assert_eq!(line("eve@example.org"), "Failed permanently · no MX · DNS error");
        assert_eq!(line("amy@example.org"), "Waiting to be delivered");
        assert!(d.iter().any(|(k, v)| k.is_empty() && v.starts_with("3 attempts so far")));
    }
}
