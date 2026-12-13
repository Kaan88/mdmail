//! Durable IDs for JMAP creates whose HTTP response can be lost.
//! A pending create retains its exact request locally so a retry uses the same content and Message-ID.
use crate::jmap::{Client, Outgoing};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

static ACTIVE: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

pub(crate) const SEND_UNKNOWN: &str = "Sending status unknown — checking…";
pub(crate) const SEND_UNCONFIRMED: &str = "Could not confirm delivery. The message may have gone out without a copy in Sent.";
const SUBMISSION_WAIT_SECONDS: i64 = 120;
pub(crate) const DRAFT_UNKNOWN: &str = "Draft save status unknown. Checking for the server copy…";

#[derive(Clone)]
pub(crate) enum Phase {
    Create,
    Submit(String),
    Saved(String),
    Sent(String),
}

pub(crate) enum RecoveredSend {
    None,
    Draft(String),
    Sent { same_content: bool },
}

pub(crate) struct Operation {
    path: PathBuf,
    pub message_id: String,
    content: String,
    draft_content: String,
    pub same_content: bool,
    pub same_draft: bool,
    pub original: Option<Value>,
    pub copy: Option<Value>,
    pub backup: Option<Value>,
    pub create_payload: Option<Value>,
    pub unconfirmed: bool,
    pub dispatch_state: Option<String>,
    pub missing_since: Option<i64>,
    pub phase: Option<Phase>,
}

fn digest(value: impl AsRef<[u8]>) -> String { crate::hex_lower(Sha256::digest(value)) }

fn draft_fields(o: &Outgoing) -> Value {
    let attachments = o.attachments.iter().map(|a| json!([a.blob_id, a.name, a.mime, a.size])).collect::<Vec<_>>();
    let inline = o.inline.iter().map(|(cid, a)| json!([cid, a.blob_id, a.name, a.mime, a.size])).collect::<Vec<_>>();
    let mut fields = json!({
        "from": o.from, "override": o.from_override, "subAddress": o.sub_address,
        "identity": o.identity_id, "to": o.to, "cc": o.cc, "bcc": o.bcc, "subject": o.subject,
        "text": o.text, "html": o.html, "attachments": attachments, "inline": inline,
        "inReplyTo": o.in_reply_to, "references": o.references, "answering": o.answering,
        "forwarding": o.forwarding, "receipt": o.read_receipt, "dsn": o.request_dsn, "priority": o.priority,
        "classification": o.classification.map(|label| label.name()), "keywords": o.keywords,
        "missing": o.missing_attachments, "signature": o.draft_signature
    });
    if !o.missing_files.is_empty() { fields["missingFiles"] = json!(o.missing_files); }
    if o.rich_compose == Some(true) { fields["richDraft"] = json!(o.forward_cid_attachments); }
    if !o.body_origins.is_empty() { fields["bodyOrigins"] = json!(o.body_origins); }
    if !o.plain_image_parts.is_empty() { fields["plainImageParts"] = json!(o.plain_image_parts); }
    fields
}

pub(crate) fn journal_path(c: &Client, kind: &str, scope: &str) -> PathBuf {
    let name = digest(json!([c.state_key(), kind, scope]).to_string());
    crate::account_data_dir().join("mail-operations").join(c.login_key()).join(format!("{name}.json"))
}

/// A parked or autosaved draft must keep its unresolved send when reopened by Email ID.
pub(crate) fn remember_unconfirmed_draft(c: &Client, scope: &str, id: &str) -> Result<(), String> {
    let Some(record) = unconfirmed_record(c, scope) else { return Ok(()); };
    let link = json!({"scope": scope, "messageId": record["messageId"]});
    crate::settings::write_text(&journal_path(c, "unconfirmed-draft", id), &link.to_string())
        .map_err(|_| "Could not record the unresolved send for this draft.".into())
}

pub(crate) fn unconfirmed_draft_scope(c: &Client, id: &str) -> Option<String> {
    let link: Value = serde_json::from_str(&std::fs::read_to_string(journal_path(c, "unconfirmed-draft", id)).ok()?).ok()?;
    let scope = link["scope"].as_str()?;
    let record = unconfirmed_record(c, scope)?;
    (record["messageId"] == link["messageId"]).then(|| scope.to_owned())
}

fn unconfirmed_record(c: &Client, scope: &str) -> Option<Value> {
    let record: Value = serde_json::from_str(&std::fs::read_to_string(journal_path(c, "send", scope)).ok()?).ok()?;
    (record["phase"] == "submit" && record["unconfirmed"] == true && record["messageId"].is_string()).then_some(record)
}

impl Operation {
    pub fn open(c: &Client, kind: &str, o: &Outgoing, replace: Option<&str>) -> Result<Self, String> {
        let draft = draft_fields(o);
        let exact_draft = digest(draft.to_string());
        // Compare recovered content in the same form as the editor restores it. Keep the
        // exact message fingerprint for Send retries and for matching older journals.
        let draft_content = if kind == "send" {
            let recovered = crate::recovery::Entry::from_outgoing("", "", "", "", 0, o).to_outgoing();
            digest(draft_fields(&recovered).to_string())
        } else { exact_draft.clone() };
        let mut send = json!([draft, o.hold_seconds, o.send_at]);
        if let Some(filing) = &o.scheduled_filing {
            if let Some(parts) = send.as_array_mut() { parts.push(json!(filing)); }
        }
        let content = digest(send.to_string());
        let scope = o.operation_scope.as_deref().or(replace).unwrap_or(&content);
        let path = journal_path(c, kind, scope);
        let unknown = if kind == "send" { SEND_UNKNOWN } else { DRAFT_UNKNOWN };
        if !ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).insert(path.clone()) { return Err(unknown.into()); }
        let mut op = Self { path, message_id: String::new(), content, draft_content,
            same_content: true, same_draft: true, original: None, copy: None,
            backup: None, create_payload: None, unconfirmed: false, dispatch_state: None, missing_since: None, phase: None };
        match std::fs::read_to_string(&op.path) {
            Ok(text) => {
                let data: Value = serde_json::from_str(&text).map_err(|_| unknown)?;
                let invalid = unknown;
                op.message_id = data["messageId"].as_str().filter(|s| !s.is_empty()).ok_or(invalid)?.into();
                let stored = data["content"].as_str().ok_or(invalid)?;
                op.same_content = stored == op.content;
                op.same_draft = data["draftContent"].as_str()
                    .map_or(op.same_content, |hash| hash == op.draft_content || hash == exact_draft);
                op.content = stored.to_string();
                op.draft_content = data["draftContent"].as_str().unwrap_or("").to_string();
                op.original = data["original"].as_object().map(|object| Value::Object(object.clone()));
                op.copy = data["copy"].as_object().cloned().map(Value::Object);
                op.backup = data["backup"].as_object().cloned().map(Value::Object);
                op.create_payload = data["create"].as_object().cloned().map(Value::Object);
                op.unconfirmed = data["unconfirmed"] == true;
                op.dispatch_state = data["dispatchState"].as_str().map(String::from);
                op.missing_since = data["missingSince"].as_i64();
                op.phase = Some(match data["phase"].as_str() {
                    Some("create") => Phase::Create,
                    Some("submit") => Phase::Submit(object_id(&data).ok_or(invalid)?.into()),
                    Some("saved") => Phase::Saved(object_id(&data).ok_or(invalid)?.into()),
                    Some("sent") => Phase::Sent(object_id(&data).ok_or(invalid)?.into()),
                    _ => return Err(invalid.into()),
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut random = [0u8; 16];
                getrandom::fill(&mut random).map_err(|_| "Could not generate a mail operation ID.")?;
                let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
                op.message_id = format!("{token}@mdmail.invalid");
            }
            Err(_) => return Err(unknown.into()),
        }
        Ok(op)
    }

    pub fn record(&mut self, phase: Phase) -> Result<(), String> {
        let (name, email) = match &phase {
            Phase::Create => ("create", None),
            Phase::Submit(id) => ("submit", Some(id)),
            Phase::Saved(id) => ("saved", Some(id)),
            Phase::Sent(id) => ("sent", Some(id)),
        };
        let create = matches!(phase, Phase::Create).then_some(self.create_payload.as_ref()).flatten();
        let data = json!({"messageId": self.message_id, "content": self.content, "draftContent": self.draft_content,
            "phase": name, "emailId": email, "original": self.original, "copy": self.copy,
            "backup": self.backup, "unconfirmed": self.unconfirmed, "create": create,
            "dispatchState": self.dispatch_state, "missingSince": self.missing_since});
        crate::settings::write_text(&self.path, &data.to_string()).map_err(|_| "Could not save the mail operation on this device.")?;
        if !matches!(phase, Phase::Create) { self.create_payload = None; }
        self.phase = Some(phase);
        Ok(())
    }

    pub fn begin(&mut self, phase: Phase, state: Option<String>) -> Result<(), String> {
        self.dispatch_state = state;
        self.missing_since = matches!(phase, Phase::Submit(_)).then(|| chrono::Utc::now().timestamp());
        self.record(phase)
    }

    pub fn submission_check(&mut self, email: &str) -> Result<&'static str, String> {
        if self.unconfirmed { return Ok(SEND_UNCONFIRMED); }
        let now = chrono::Utc::now().timestamp();
        if self.missing_since.is_none() {
            self.missing_since = Some(now);
            self.record(Phase::Submit(email.into())).map_err(|_| SEND_UNCONFIRMED)?;
        }
        Ok(if self.missing_since.is_some_and(|at| now.saturating_sub(at) >= SUBMISSION_WAIT_SECONDS) {
            SEND_UNCONFIRMED
        } else { SEND_UNKNOWN })
    }

    /// Match the recovery entry to the submitted version before saving a separate copy.
    pub fn send_recovery(&self, client: &Client, scope: Option<&str>) -> Option<Outgoing> {
        let id = scope?;
        let entry = crate::recovery::left_for(client.login_key(), &[]).into_iter().find(|entry| {
            entry.id == id && entry.draft_account.as_ref().is_none_or(|account| account == &client.account)
        })?;
        let mut saved = entry.to_outgoing();
        if self.draft_content != digest(draft_fields(&saved).to_string()) { return None; }
        saved.replaces_draft = None;
        saved.operation_scope = Some(format!("{id}-submit-recovery"));
        Some(saved)
    }

    pub fn clear_checked(&mut self) -> std::io::Result<()> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        self.phase = None;
        self.create_payload = None;
        Ok(())
    }

    pub fn clear(&mut self) { let _ = self.clear_checked(); }
}

fn object_id(data: &Value) -> Option<&str> { data["emailId"].as_str().filter(|id| !id.is_empty()) }

impl Drop for Operation {
    fn drop(&mut self) { ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.path); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sent_rich_draft_with_delivery_options_matches_its_disk_recovery() {
        let client = Client::fake("https://recovered-receipt.example.test", "a", &[], |_| unreachable!());
        let mut sent = Outgoing {
            operation_scope: Some("receipt-test".into()),
            from: "Sender <sender@example.test>".into(), to: "to@example.test".into(),
            subject: "Recovery options".into(), text: "Bold and plain".into(),
            html: Some("<div><strong>Bold</strong> and plain</div>".into()),
            identity_id: Some("identity-id".into()), sub_address: Some("sender+tag@example.test".into()),
            read_receipt: true, keywords: vec!["$flagged".into()], hold_seconds: 5, ..Default::default()
        };
        let path = crate::config_dir().join("recovery-option-test").join("drafts.json");
        let entry = crate::recovery::Entry::from_outgoing("receipt-test", "a", "Draft", "", 0, &sent);
        crate::recovery::put_at(&path, entry).unwrap();
        let entry = crate::recovery::read_at(&path).remove(0);
        let restored = entry.to_outgoing();
        assert!(restored.read_receipt);
        assert_eq!(restored.keywords, sent.keywords);
        assert_eq!(restored.sub_address, sent.sub_address);
        assert_eq!(restored.identity_id, sent.identity_id);
        let mut operation = Operation::open(&client, "send", &sent, None).unwrap();
        operation.record(Phase::Sent("submission".into())).unwrap();
        drop(operation);
        assert!(matches!(client.recovered_send(&restored).unwrap(), RecoveredSend::Sent { same_content: true }));
        sent.subject.push_str(" edited");
        assert!(matches!(client.recovered_send(&sent).unwrap(), RecoveredSend::Sent { same_content: false }));
    }
}
