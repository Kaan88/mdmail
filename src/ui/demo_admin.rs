//! The demo's Stalwart admin (`MDMAIL_DEMO`): the tables `admin::fetch_section` would give for a
//! small made-up server, the same rows as the mockup (docs/mockups/admin.html). The dashboard's
//! demo is `dashboard::demo_tab`. Nothing here reaches a server; everyone is made up
//! (example.org, example.net, example.com).
use crate::admin::{AdminPage, AdminRow};

/// The demo server's name (the admin sidebar's head).
pub const HOST: &str = "mail.example.org";

fn page(cols: [&str; 4], rows: &[[&str; 4]], note: &str) -> AdminPage {
    AdminPage {
        cols: cols.iter().map(|c| c.to_string()).collect(),
        rows: rows.iter().enumerate().map(|(i, r)| AdminRow {
            id: format!("d{i}"), c1: r[0].into(), c2: r[1].into(), c3: r[2].into(), c4: r[3].into(),
        }).collect(),
        tiles: vec![],
        note: note.into(),
    }
}

/// The demo's queued messages, kept between loads so a delete sticks (ids d0, d1, d2).
static QUEUE: std::sync::Mutex<Option<Vec<AdminRow>>> = std::sync::Mutex::new(None);

fn queue_rows() -> Vec<AdminRow> {
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    q.get_or_insert_with(|| page(["", "", "", ""], &[
        ["ops@partner.example.net", "robin.ashgrove@example.org", "2 Dec 2026 14:40", "48 KB"],
        ["events@venue.example.com, bookings@venue.example.com", "delia.marsh@example.org", "2 Dec 2026 14:55", "1.2 MB"],
        ["archive@legacy.example.net", "noreply@example.org", "2 Dec 2026 16:10", "12 KB"],
    ], "").rows).clone()
}

/// Deletes a queued message of the demo's queue; false when it is not there.
pub fn delete_queued(id: &str) -> bool {
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let rows = q.get_or_insert_with(Vec::new);
    let n = rows.len();
    rows.retain(|r| r.id != id);
    rows.len() != n
}

/// The queue's length (the sidebar's count).
pub fn queue_len() -> usize { queue_rows().len() }

/// Starts the demo's queue again (a new demo session).
pub fn reset() { *QUEUE.lock().unwrap_or_else(|e| e.into_inner()) = None; }

/// A section of the demo server, as `admin::fetch_section` gives a live one.
pub fn section(section: &str, sub: &str) -> AdminPage {
    match section {
        "accounts" => page(["Name", "Domain", "Type", "Quota"], &[
            ["ada.fernwood@example.org", "example.org", "Individual", "5 GB"],
            ["admin@example.org", "example.org", "Individual", ""],
            ["billing@example.org", "example.org", "Group", ""],
            ["delia.marsh@example.org", "example.org", "Individual", "10 GB"],
            ["ellis.quarry@example.net", "example.net", "Individual", "5 GB"],
            ["finance@example.org", "example.org", "List", ""],
            ["hal.brook@example.org", "example.org", "Individual", "5 GB"],
            ["info@example.net", "example.net", "Group", ""],
            ["jun.okada@example.org", "example.org", "Individual", "20 GB"],
            ["lena.voss@example.com", "example.com", "Individual", "5 GB"],
            ["marta.ilves@example.org", "example.org", "Individual", "5 GB"],
            ["noreply@example.org", "example.org", "Individual", "1 GB"],
            ["ops@example.org", "example.org", "Group", ""],
            ["paz.rivera@example.com", "example.com", "Individual", "10 GB"],
            ["robin.ashgrove@example.org", "example.org", "Individual", "10 GB"],
            ["sales@example.com", "example.com", "List", ""],
            ["support@example.org", "example.org", "Group", ""],
            ["tomas.reed@example.net", "example.net", "Individual", "5 GB"],
            ["una.grey@example.org", "example.org", "Individual", "5 GB"],
            ["wren.hale@example.org", "example.org", "Individual", "5 GB"],
        ], ""),
        "domains" => page(["Domain", "Description", "", ""], &[
            ["example.org", "Main domain", "", ""],
            ["example.net", "Support and legacy addresses", "", ""],
            ["example.com", "Sales", "", ""],
            ["lists.example.org", "Mailing lists", "", ""],
        ], ""),
        "queue" => {
            let mut p = page(["Recipients", "From", "Next retry", "Size"], &[], "");
            p.rows = queue_rows();
            p
        }
        "reports" => page(["Reporter", "Received", "Period", "Expires"], &[
            ["dmarc-reports@mail.example.com", "2 Dec 2026 06:12", "1 Dec 2026 00:00 \u{2013} 1 Dec 2026 23:59", "1 Jan 2027 06:12"],
            ["noreply-dmarc@example.net", "2 Dec 2026 04:40", "1 Dec 2026 00:00 \u{2013} 1 Dec 2026 23:59", "1 Jan 2027 04:40"],
            ["reports@mx.example.com", "1 Dec 2026 07:02", "30 Nov 2026 00:00 \u{2013} 30 Nov 2026 23:59", "31 Dec 2026 07:02"],
            ["dmarc@relay.example.org", "1 Dec 2026 05:18", "30 Nov 2026 00:00 \u{2013} 30 Nov 2026 23:59", "31 Dec 2026 05:18"],
        ], ""),
        "logs" => page(["Time", "Level", "Event", "Details"], &[
            ["2 Dec 2026 14:32", "info", "smtp.connection-start", "remoteIp = 192.0.2.14, listenerId = smtp"],
            ["2 Dec 2026 14:31", "warn", "auth.failed", "accountName = admin, remoteIp = 198.51.100.7"],
            ["2 Dec 2026 14:31", "info", "delivery.delivered", "to = ops@partner.example.net"],
            ["2 Dec 2026 14:30", "error", "delivery.attempt-failed", "reason = connection refused, host = mx.legacy.example.net"],
            ["2 Dec 2026 14:29", "info", "imap.connection-start", "remoteIp = 203.0.113.40"],
            ["2 Dec 2026 14:28", "info", "message-ingest.ham", "accountId = ada.fernwood"],
            ["2 Dec 2026 14:27", "warn", "security.ip-blocked", "remoteIp = 198.51.100.7"],
            ["2 Dec 2026 14:25", "info", "queue.message-queued", "from = delia.marsh@example.org"],
            ["2 Dec 2026 14:24", "info", "http.connection-start", "remoteIp = 203.0.113.40"],
            ["2 Dec 2026 14:22", "info", "store.blob-write", "size = 48231"],
        ], ""),
        "tasks" if sub == "failed" => page(["Task type", "Due", "Status", "Details"], &[
            ["Send TLS report \u{b7} example.net", "1 Dec 2026 00:05", "Failed", "After 5 attempts: connection refused"],
        ], "Background tasks that failed permanently and need operator action."),
        "tasks" if sub == "index" => page(["Index", "Partition", "Queued (updates / deletions)", "Status"], &[
            ["Email", "0", "12 / 0", "Running"],
            ["Calendar", "0", "0 / 0", "Running"],
            ["Contacts", "0", "3 / 1", "Running"],
            ["File", "0", "0 / 0", "Running"],
        ], "Search index processing per account and index."),
        "tasks" => page(["Task type", "Due", "Status", "Details"], &[
            ["Store maintenance", "2 Dec 2026 15:00", "Pending", ""],
            ["DKIM key rotation \u{b7} example.org", "2 Dec 2026 18:00", "Pending", ""],
            ["Build DMARC aggregate reports", "3 Dec 2026 00:00", "Pending", ""],
            ["Send DMARC report \u{b7} example.net", "3 Dec 2026 00:05", "Retry #2", "dns lookup timed out"],
            ["Account maintenance \u{b7} ada.fernwood", "3 Dec 2026 03:00", "Pending", ""],
            ["ACME certificate renewal \u{b7} example.com", "9 Dec 2026 03:00", "Pending", ""],
        ], "Background tasks scheduled for execution, soonest first."),
        "cluster" if sub == "roles" => page(["Name", "Description", "Tasks", "Listeners"], &[
            ["primary", "Runs the scheduled tasks", "acme, dkim, reports +4", "smtp, imap, http"],
            ["edge", "Inbound mail only", "All", "smtp"],
        ], "Cluster node roles with their enabled tasks and listeners."),
        "cluster" => page(["Node ID", "Hostname", "Last renewal", "Status"], &[
            ["1", "mx1.example.org", "2 Dec 2026 14:32", "Active"],
            ["2", "mx2.example.org", "2 Dec 2026 14:32", "Active"],
            ["3", "mx3.example.org", "2 Dec 2026 13:58", "Stale"],
        ], "Coordinator: in-memory store. Nodes with their last lease renewal and status."),
        "actions" => crate::admin::actions_page(),
        _ => AdminPage::default(),
    }
}

/// The demo's row details (`admin::fetch_details`), made up like the rest.
pub fn details(id: &str) -> Result<Vec<(String, String)>, String> {
    if id.starts_with("dns:") {
        return Ok(crate::admin::zone_records("example.org. IN MX 10 mail.example.org.\n\
            example.org. IN TXT \"v=spf1 mx -all\"\n\
            _dmarc.example.org. IN TXT \"v=DMARC1; p=reject; rua=mailto:postmaster@example.org\"\n\
            202612e._domainkey.example.org. IN TXT \"v=DKIM1; k=ed25519; p=MCowBQYDK2VwAyEA\"\n\
            mail.example.org. IN A 192.0.2.10\n\
            _submissions._tcp.example.org. IN SRV 0 1 465 mail.example.org.\n\
            _imaps._tcp.example.org. IN SRV 0 1 993 mail.example.org.\n"));
    }
    Ok(crate::admin::queue_details(&serde_json::json!({"returnPath": "robin.ashgrove@example.org", "recipients": {
        "ops@partner.example.net": {"retryCount": 2, "retryDue": "2026-12-02T14:40:00Z", "status": {"@type": "TemporaryFailure",
            "errorType": "unexpectedResponse", "responseCode": 451, "responseEnhanced": "4.7.1", "responseMessage": "Greylisted, try again later", "responseHostname": "mx.partner.example.net"}},
    }})))
}

/// What the demo's actions answer (nothing runs).
pub fn run_action(id: &str) -> Result<Vec<(String, String)>, String> {
    Ok(match id {
        "ClassifySpam" => vec![
            ("score".into(), "4.2".into()),
            ("result".into(), "ham".into()),
            ("tags.BAYES_HAM.score".into(), "-1.5".into()),
            ("tags.DMARC_POLICY_ALLOW.score".into(), "-0.5".into()),
            ("tags.MID_RHS_MATCH_FROM.score".into(), "0.1".into()),
            ("warnings".into(), "\u{2014}".into()),
        ],
        "TroubleshootDmarc" => vec![
            ("spfEhloResult".into(), "pass".into()),
            ("spfMailFromResult".into(), "pass".into()),
            ("dkimResults[1]".into(), "pass".into()),
            ("dmarcResult".into(), "pass".into()),
        ],
        _ => vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_server_has_every_section() {
        for (s, sub) in [("accounts", ""), ("domains", ""), ("queue", ""), ("reports", ""), ("logs", ""), ("tasks", "scheduled"), ("tasks", "failed"), ("tasks", "index"), ("cluster", "nodes"), ("cluster", "roles"), ("actions", "")] {
            let p = section(s, sub);
            assert!(!p.rows.is_empty() && !p.cols.is_empty(), "{s} {sub}");
            // made-up addresses only
            for r in &p.rows {
                for c in [&r.c1, &r.c2, &r.c3, &r.c4] {
                    if let Some((_, d)) = c.split_once('@') { assert!(d.contains("example."), "{c}"); }
                }
            }
        }
    }

    #[test]
    fn a_queued_message_deleted_stays_deleted() {
        reset();
        assert_eq!(queue_len(), 3);
        assert!(delete_queued("d0"));
        assert!(!delete_queued("d0"));
        assert_eq!(section("queue", "").rows.len(), 2);
        reset();
        assert_eq!(queue_len(), 3);
    }
}
