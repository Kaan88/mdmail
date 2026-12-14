//! The status line as a value: what was said, how it should look, what the toast offers, and
//! which write it answers. Nothing here (or at a call site) reads the words to decide how a line
//! looks: the one who says it says what kind it is.

use std::ops::Deref;

/// How a status line looks and how long it stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StatusKind {
    /// Progress or a plain note.
    Info,
    /// Something was done.
    Success,
    /// Something did not (fully) happen, or was refused: nothing is lost.
    Warning,
    /// A failure.
    Error,
}

/// What a status toast offers besides closing.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum StatusAction {
    /// Do mail action `action` on `ids` again (a mail write failed and the rows are back).
    RetryMail(MailRetry),
    /// Put a finished change back as it was (a drag that moved something).
    /// `login` is the account it was made in: Undo does nothing for another one.
    Undo { login: String, op: UndoOp },
    /// Restart now: the update that was downloaded is ready.
    Restart,
    /// Offer a confirmation after a draft could not be saved at quit.
    QuitWithoutSaving,
    ReviewQuitDraft(crate::parked::QuitDraft),
    /// Move the message of canceled scheduled send `submission` back to Drafts again (the cancel
    /// went through, the move did not).
    RetryDraftRestore(String),
    /// Move the message of scheduled send `submission`, canceled by a reschedule the server did
    /// not answer and found not sent, back to Drafts.
    MoveToDrafts(String),
}

/// A change the toast's Undo link reverses, with what it needs to do so.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum UndoOp {
    /// An event dragged to a new time: move occurrence `id` back to its old start.
    CalendarMove { id: String, to: chrono::NaiveDateTime, all_day: bool, scope: i32 },
    /// An invitation reply changed: send a new RSVP restoring the previous answer for the same scope
    /// only if the event still holds `(expected_status, expected_note)`.
    CalendarRsvp {
        id: String,
        rid: Option<String>,
        scope: i32,
        pid: String,
        status: String,
        note: Option<String>,
        expected_status: String,
        expected_note: String,
    },
    /// An occurrence of a repeating task ticked off: open occurrence `rid` of task `id` again.
    TaskReopen { id: String, rid: String },
    /// The tasks that were completed together from the Tasks list.
    TaskBatch(Vec<super::calendar_view::TaskRestore>),
    /// Cancel the row completions waiting for the batching timer.
    TaskPending,
    /// Reverse a completion as soon as this write returns.
    TaskSaving(u64),
    /// Folders reordered or moved in the tree: each folder's old `parentId` and `sortOrder`.
    FolderOrder(Vec<(String, serde_json::Value)>),
    /// Files moved: the `FileNode/set` of each (account, arguments) that puts it back.
    FilesMove(Vec<(String, serde_json::Value)>),
}

/// A mail action to do again: what it was, on which rows, from which folder, for which login.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct MailRetry {
    pub ids: Vec<String>,
    pub action: String,
    pub expanded: bool,
    /// The original memberships checked by a search move, including a reversible Delete.
    pub move_scope: Option<Vec<(String, String)>>,
    pub folder: String,
    /// The question before the action (a delete for good) was already answered.
    pub confirmed: bool,
    /// The login the rows belong to: Retry does nothing for another account.
    pub login: String,
}

impl StatusAction {
    /// The label of the toast's link.
    pub(super) fn label(&self) -> &'static str {
        match self {
            StatusAction::RetryMail(_) | StatusAction::RetryDraftRestore(_) => "Retry",
            StatusAction::Undo { .. } => "Undo",
            StatusAction::Restart => "Restart to update",
            StatusAction::QuitWithoutSaving => "Quit without saving…",
            StatusAction::ReviewQuitDraft(_) => "Review quit options…",
            StatusAction::MoveToDrafts(_) => "Move to Drafts",
        }
    }
}

/// The write a status answers: the same `key` is the same thing being written, and a larger
/// `ticket` is a later try of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StatusTie { pub key: String, pub ticket: u64 }

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Status {
    text: String,
    kind: StatusKind,
    action: Option<StatusAction>,
    tie: Option<StatusTie>,
}

impl Status {
    pub(super) fn new(kind: StatusKind, text: impl Into<String>) -> Status {
        Status { text: text.into(), kind, action: None, tie: None }
    }
    pub(super) fn empty() -> Status { Status::new(StatusKind::Success, "") }
    pub(super) fn info(text: impl Into<String>) -> Status { Status::new(StatusKind::Info, text) }
    pub(super) fn success(text: impl Into<String>) -> Status { Status::new(StatusKind::Success, text) }
    pub(super) fn warning(text: impl Into<String>) -> Status { Status::new(StatusKind::Warning, text) }
    pub(super) fn error(text: impl Into<String>) -> Status { Status::new(StatusKind::Error, text) }

    pub(super) fn with_action(mut self, action: StatusAction) -> Status { self.action = Some(action); self }
    pub(super) fn tied(mut self, key: impl Into<String>, ticket: u64) -> Status {
        self.tie = Some(StatusTie { key: key.into(), ticket });
        self
    }

    pub(super) fn text(&self) -> &str { &self.text }
    pub(super) fn kind(&self) -> StatusKind { self.kind }
    pub(super) fn action(&self) -> Option<&StatusAction> { self.action.as_ref() }
    pub(super) fn tie(&self) -> Option<&StatusTie> { self.tie.as_ref() }
    /// A warning or an error: it looks like one and stays until closed.
    pub(super) fn is_problem(&self) -> bool { matches!(self.kind, StatusKind::Warning | StatusKind::Error) }

    pub(super) fn append(&mut self, more: &str) { self.text.push_str(more); }
    pub(super) fn clear(&mut self) { *self = Status::empty(); }

    /// The line answers write `key` try `ticket`: it says so, unless a later try already said its
    /// own (an older try finishing late leaves the newer line alone).
    pub(super) fn answers_newer(&self, key: &str, ticket: u64) -> bool {
        self.tie.as_ref().is_some_and(|t| t.key == key && t.ticket > ticket)
    }

    /// Write `key` try `ticket` succeeded: the line that said it failed goes, whatever else is
    /// said stays. True when it went.
    pub(super) fn clear_answered(&mut self, key: &str, ticket: u64) -> bool {
        if self.tie.as_ref().is_some_and(|t| t.key == key && t.ticket <= ticket) { self.clear(); true } else { false }
    }
}

/// A text said as one kind of status: `"x".as_warning()`.
pub(super) trait AsStatus: Into<String> + Sized {
    fn as_info(self) -> Status { Status::info(self) }
    fn as_warning(self) -> Status { Status::warning(self) }
    fn as_error(self) -> Status { Status::error(self) }
}
impl<T: Into<String>> AsStatus for T {}

/// The lines the shell says about the failures people most often meet, in one place: each says its
/// kind, so no call site decides it by reading the words.
pub(super) mod says {
    use super::{MailRetry, Status, StatusAction};

    /// A mail write the shell refused before sending (`why`), or that failed outright: the rows are
    /// back and Retry does the action again.
    pub(in crate::ui::window) fn mail_write_failed(text: String, retry: MailRetry) -> Status {
        Status::error(text).with_action(StatusAction::RetryMail(retry))
    }

    /// Some rows of a write did not go: skipped (a delete that was not allowed) or not changed.
    pub(in crate::ui::window) fn mail_rows_failed(permanent: bool, total: usize, reasons: &str, retry: MailRetry) -> Status {
        let n = retry.ids.len();
        let text = if permanent { format!("{n} of {total} messages were skipped. {reasons}") } else { format!("{n} of {total} messages could not be changed. {reasons}") };
        let s = if permanent { Status::warning(text) } else { Status::error(text) };
        s.with_action(StatusAction::RetryMail(retry))
    }

    /// An account or folder that would not open.
    pub(in crate::ui::window) fn open_failed(what: &str, why: &str) -> Status { Status::error(format!("Couldn't open {what}: {why}")) }

    /// A saved sign-in the server turned down.
    pub(in crate::ui::window) fn sign_in_again(account: &str) -> Status { Status::warning(format!("{account} needs to sign in again. Open Manage accounts.")) }

    /// A file or attachment that would not open.
    pub(in crate::ui::window) fn file_open_failed(name: &str, why: &str) -> Status { Status::error(format!("Could not open {name}: {why}")) }
}

impl Default for Status { fn default() -> Status { Status::empty() } }

/// A line said without a kind is a plain note of something done, as every line was before.
impl From<String> for Status { fn from(text: String) -> Status { Status::success(text) } }
impl From<&str> for Status { fn from(text: &str) -> Status { Status::success(text) } }

impl Deref for Status {
    type Target = str;
    fn deref(&self) -> &str { &self.text }
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.text) }
}

/// The automation channel reads a status as its text.
impl serde::Serialize for Status {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(&self.text) }
}

impl PartialEq<str> for Status { fn eq(&self, other: &str) -> bool { self.text == other } }
impl PartialEq<&str> for Status { fn eq(&self, other: &&str) -> bool { self.text == *other } }
impl PartialEq<String> for Status { fn eq(&self, other: &String) -> bool { &self.text == other } }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_success_clears_only_the_failure_it_answers() {
        let mut s = Status::error("Could not save task notes: offline").tied("note:a", 3);
        assert!(!s.clear_answered("note:b", 9), "another write's success leaves it");
        assert!(!s.clear_answered("note:a", 2), "an older try finishing late leaves it");
        assert!(s.clear_answered("note:a", 3));
        assert!(s.is_empty());
        let mut unrelated = Status::error("Could not copy");
        assert!(!unrelated.clear_answered("note:a", 3));
        assert_eq!(unrelated.kind(), StatusKind::Error);
    }

    #[test]
    fn a_plain_line_is_a_success_and_a_problem_is_not() {
        assert_eq!(Status::from("Copied").kind(), StatusKind::Success);
        assert!(Status::warning("x").is_problem() && Status::error("x").is_problem());
        assert!(!Status::info("x").is_problem() && !Status::success("x").is_problem());
    }
}
