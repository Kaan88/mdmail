//! Event-backed transcript. Row indices stay stable for pending replies and selection.
use super::*;
use crate::assistant::redact::Redactor;

use mdshared_ui::feed::Feed;

pub(super) type ReplyTarget = tools::mail::DraftTarget;

pub(super) enum Row {
    UndoHistory,
    User { text: String, passage: String },
    Answer { text: String, reply: Option<ReplyTarget> },
    Step { call: ai::ToolCall, result: tools::Outcome, expanded: bool, undo_status: UndoStatus },
    MailTransfer { change: tools::mail::MailChange, undo_status: UndoStatus },
    Approval { card: Approval, approved: Option<bool>, automatic: bool, links_open: bool },
    Error(String),
    Copy { start: usize },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum UndoStatus { #[default] Ready, Running, Retry(String), Undone, Dismissed }

impl UndoStatus {
    pub fn available(&self) -> bool { matches!(self, Self::Ready | Self::Retry(_)) }

    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Ready => None, Self::Running => Some("Undoing…"), Self::Retry(status) => Some(status),
            Self::Undone => Some("Undone"), Self::Dismissed => Some("Undo dismissed"),
        }
    }
}

fn redact_draft(target: &mut ReplyTarget, redact: &impl Fn(&str) -> String) {
    target.subject = redact(&target.subject);
    target.sender = redact(&target.sender);
    target.account_name = redact(&target.account_name);
}

impl Row {
    pub fn transfer(&self) -> Option<(&tools::mail::MailChange, &UndoStatus)> {
        match self {
            Self::MailTransfer { change, undo_status } => Some((change, undo_status)),
            Self::Step { result, undo_status, .. } => Some((result.mail_change.as_ref()?, undo_status)),
            _ => None,
        }
    }

    fn transfer_mut(&mut self) -> Option<(&mut tools::mail::MailChange, &mut UndoStatus)> {
        match self {
            Self::MailTransfer { change, undo_status } => Some((change, undo_status)),
            Self::Step { result, undo_status, .. } => Some((result.mail_change.as_mut()?, undo_status)),
            _ => None,
        }
    }

    fn redact(&mut self, redactor: &Redactor) {
        let safe = |text: &str| redactor.outgoing_text(text);
        let redact_optional = |text: &mut Option<String>| {
            if let Some(text) = text { *text = safe(text); }
        };
        match self {
            Row::User { text, passage } => { *text = safe(text); *passage = safe(passage); }
            Row::Answer { text, reply } => {
                *text = safe(text);
                if let Some(target) = reply { redact_draft(target, &safe); }
            }
            Row::Step { call, result, undo_status, .. } => {
                call.id = safe(&call.id);
                if tools::find(&call.name).is_none() { call.name = safe(&call.name); }
                redactor.redact_data(&mut call.args);
                result.content = safe(&result.content);
                for found in &mut result.found { redactor.redact_data(&mut found.header); }
                if let Some((_, label)) = &mut result.navigation { *label = safe(label); }
                if let Some(target) = &mut result.draft_target { redact_draft(target, &safe); }
                if let Some(change) = &mut result.mail_change { change.summary = safe(&change.summary); }
                if let UndoStatus::Retry(status) = undo_status { *status = safe(status); }
            }
            Row::MailTransfer { change, undo_status } => {
                change.summary = safe(&change.summary);
                if let UndoStatus::Retry(status) = undo_status { *status = safe(status); }
            }
            Row::Approval { card, .. } => {
                card.description = safe(&card.description);
                card.confirm_label = safe(&card.confirm_label);
                redact_optional(&mut card.account);
                redact_optional(&mut card.details);
                redact_optional(&mut card.html_links);
            }
            Row::Error(text) => *text = safe(text),
            Row::Copy { .. } | Row::UndoHistory => {}
        }
    }
}

pub(super) struct Entry {
    pub row: Row,
    pub page: Option<super::render::Page>,
    pub id: u64,
    pub revision: u64,
    pub rich: Option<mdshared_ui::seltext::rich::RichView>,
    pub style: Option<(f32, f32, f32, Palette, bool)>,
    pub raw_mask_at: Option<usize>,
}

pub(super) struct Log {
    pub id: Arc<()>, pub(super) chat_id: Arc<()>,
    pub(super) redactor: Redactor,
    pub rows: Vec<Entry>,
    pub streaming: Option<usize>,
    pub pending: Option<usize>,
    pub feed: Feed,
    pub dirty: Option<usize>,
    pub layouts: std::cell::RefCell<transcript::Layouts>,
    pub sources: LinkSources,
    pub redactions: u64,
    pub accessibility_revision: u64,
    pub undo_mail: std::collections::HashMap<usize, Arc<AppMail>>,
    undo_attempts: std::collections::HashMap<usize, Arc<()>>,
}

impl Default for Log {
    fn default() -> Self {
        let mut feed = Feed::new(0.0).with_gap(12.0).with_padding(12.0, 12.0).with_stick_slop(120.0);
        feed.set_unstick_on_any_user_scroll(true);
        Self {
            id: Arc::new(()), chat_id: Arc::new(()), redactor: Redactor::default(), rows: Vec::new(),
            streaming: None, pending: None, dirty: None, undo_mail: Default::default(), undo_attempts: Default::default(),
            feed, layouts: Default::default(), sources: Default::default(), redactions: 0, accessibility_revision: 0,
        }
    }
}

impl Log {
    pub fn set_redactor(&mut self, redactor: Redactor) -> bool {
        if self.redactor == redactor { return false; }
        self.redactor = redactor;
        for entry in &mut self.rows {
            entry.row.redact(&self.redactor);
            entry.page = None;
            entry.revision += 1;
            if let Some(view) = &mut entry.rich { view.clear_selection(); view.cancel(); }
        }
        self.layouts = Default::default();
        if !self.rows.is_empty() { self.mark_dirty(0); }
        true
    }

    pub fn safe_text(&self, text: &str) -> String { self.redactor.outgoing_text(text) }

    pub fn push(&mut self, mut row: Row) -> usize {
        row.redact(&self.redactor);
        let index = self.rows.len();
        static NEXT_ROW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT_ROW.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let rich = matches!(&row, Row::User { .. } | Row::Answer { .. }).then(|| {
            mdshared_ui::seltext::rich::RichView::new().select_across(true).timer_name(transcript::TIMER)
        });
        self.rows.push(Entry { row, page: None, id, revision: 0, rich, style: None, raw_mask_at: None });
        self.feed.push(0.0);
        self.changed(index);
        index
    }

    fn changed(&mut self, i: usize) {
        self.rows[i].page = None;
        self.rows[i].revision += 1;
        self.mark_dirty(i);
    }

    pub(super) fn mark_dirty(&mut self, i: usize) {
        self.accessibility_revision += 1;
        self.dirty = Some(self.dirty.map_or(i, |old| old.min(i)));
    }

    pub fn event(&mut self, event: AnswerEvent, reply: Option<&ReplyTarget>) {
        match event {
            AnswerEvent::MailContext(_) => {}
            AnswerEvent::Text(text) if text.is_empty() => {}
            AnswerEvent::Text(text) => {
                if let Some(i) = self.streaming {
                    let entry = &mut self.rows[i];
                    if let Row::Answer { text: old, .. } = &mut entry.row {
                        old.push_str(&text);
                        let safe = self.redactor.outgoing_text(old);
                        if safe != *old {
                            let at = old.bytes().zip(safe.bytes()).take_while(|(a, b)| a == b).count();
                            entry.raw_mask_at = Some(entry.raw_mask_at.map_or(at, |first| first.min(at)));
                            *old = safe;
                            self.layouts.get_mut().forget(entry.id);
                            self.redactions += 1;
                        }
                        entry.revision += 1;
                    }
                    self.mark_dirty(i);
                } else {
                    self.streaming = Some(self.push(Row::Answer { text, reply: reply.cloned() }));
                }
            }
            AnswerEvent::TurnStart => self.finish_segment(),
            AnswerEvent::Step { call, result } => {
                self.finish_segment();
                if let Some(change) = result.mail_change.as_ref().filter(|_| !result.is_error) {
                    self.push(Row::MailTransfer { change: change.clone(), undo_status: UndoStatus::Ready });
                } else {
                    self.push(Row::Step { call, result, expanded: false, undo_status: UndoStatus::Ready });
                }
            }
            AnswerEvent::Approval(card) => {
                self.finish_segment();
                let automatic = card.reply.is_none();
                let index = self.push(Row::Approval { card, approved: None, automatic, links_open: false });
                if !automatic && self.pending.is_none() { self.pending = Some(index); }
            }
            AnswerEvent::Error(error) => {
                self.finish_segment();
                self.push(Row::Error(error));
            }
            AnswerEvent::Done => {
                self.finish_segment();
                let start = self.rows.iter().rposition(|entry| matches!(entry.row, Row::User { .. })).map_or(0, |i| i + 1);
                if self.rows[start..].iter().any(|entry| matches!(entry.row, Row::Answer { .. })) {
                    self.push(Row::Copy { start });
                }
            }
        }
    }

    fn finish_segment(&mut self) {
        let Some(i) = self.streaming.take() else { return; };
        if matches!(&self.rows[i].row, Row::Answer { text, .. } if text.trim().is_empty()) {
            self.rows.pop();
            self.feed.pop();
        } else {
            self.rows[i].revision += 1;
        }
        self.mark_dirty(i);
    }

    pub fn toggle(&mut self, i: usize) {
        if let Some(Entry { row: Row::Step { expanded, .. }, .. }) = self.rows.get_mut(i) {
            *expanded = !*expanded;
            self.changed(i);
        }
    }

    pub fn begin_undo(&mut self, i: usize) -> Option<tools::mail::MailChange> {
        let (change, status) = self.rows.get_mut(i)?.row.transfer_mut()?;
        if !status.available() || !change.can_undo() { return None; }
        let change = change.clone();
        *status = UndoStatus::Running;
        self.undo_attempts.insert(i, Arc::new(()));
        self.changed(i);
        Some(change)
    }

    pub fn finish_undo(&mut self, i: usize, mut change: tools::mail::MailChange, result: Result<(), String>) -> bool {
        let Some((current, status)) = self.rows.get_mut(i).and_then(|entry| entry.row.transfer_mut()) else { return false; };
        if *status != UndoStatus::Running { return false; }
        self.undo_attempts.remove(&i);
        change.summary = std::mem::take(&mut current.summary);
        *current = change;
        *status = match result {
            Ok(()) => { self.undo_mail.remove(&i); UndoStatus::Undone }
            Err(error) => UndoStatus::Retry(self.redactor.outgoing_text(&error)),
        };
        self.changed(i);
        true
    }

    pub fn dismiss_undo(&mut self, i: usize) {
        let Some((change, status)) = self.rows.get_mut(i).and_then(|entry| entry.row.transfer_mut()) else { return; };
        if !change.can_undo() { return; }
        change.discard_undo();
        *status = UndoStatus::Dismissed;
        self.undo_attempts.remove(&i);
        self.undo_mail.remove(&i);
        self.changed(i);
    }

    pub fn undo_attempt(&self, i: usize) -> Option<Arc<()>> { self.undo_attempts.get(&i).cloned() }

    pub fn finish_attempt(&mut self, attempt: &Arc<()>, change: tools::mail::MailChange, result: Result<(), String>) -> bool {
        let Some(i) = self.undo_attempts.iter().find_map(|(i, id)| Arc::ptr_eq(id, attempt).then_some(*i)) else { return false; };
        self.finish_undo(i, change, result)
    }

    pub fn keep_undo_history(&mut self) {
        let mut previous = std::mem::take(self);
        self.id = previous.id;
        self.redactor = previous.redactor;
        self.accessibility_revision = previous.accessibility_revision + 1;
        for (index, entry) in previous.rows.into_iter().enumerate() {
            if !entry.row.transfer().is_some_and(|(change, _)| change.can_undo()) { continue; }
            if self.rows.is_empty() { self.push(Row::UndoHistory); }
            let i = self.push(entry.row);
            if let Some(mail) = previous.undo_mail.remove(&index) { self.undo_mail.insert(i, mail); }
            if let Some(attempt) = previous.undo_attempts.remove(&index) { self.undo_attempts.insert(i, attempt); }
        }
    }

    pub fn toggle_links(&mut self, i: usize) {
        if let Some(Entry { row: Row::Approval { links_open, .. }, .. }) = self.rows.get_mut(i) {
            *links_open = !*links_open;
            self.changed(i);
        }
    }

    pub fn answer(&mut self, i: usize, yes: bool) {
        let Some(Entry { row: Row::Approval { card, approved, .. }, .. }) = self.rows.get_mut(i) else { return; };
        let Some(reply) = card.reply.take() else { return; };
        *approved = Some(reply.send(yes).is_ok() && yes);
        if self.pending == Some(i) {
            self.pending = self.rows.iter().enumerate().skip(i + 1).find_map(|(index, entry)| {
                matches!(&entry.row, Row::Approval { card, .. } if card.reply.is_some()).then_some(index)
            });
        }
        self.changed(i);
    }

    pub fn reveal_pending(&mut self) {
        let Some(i) = self.pending else { return };
        self.reveal_approval(i);
    }

    pub fn reveal_approval(&mut self, i: usize) {
        let top = self.feed.top(i);
        let bottom = top + f64::from(self.feed.height(i));
        let view = f64::from(self.feed.view());
        if top < self.feed.scroll() || bottom > self.feed.scroll() + view {
            // Keep the approval controls at the foot of a preview within view.
            self.scroll_for_focus(|feed| { feed.scroll_to(bottom + 4.0 - view); });
        }
    }

    pub fn scroll_for_focus(&mut self, scroll: impl FnOnce(&mut Feed)) {
        scroll(&mut self.feed);
        // Establish the follow state from the placed viewport, even if it moved downward
        // within the slop. The pinned Feed exposes the flag only through scroll movement.
        let placed = self.feed.scroll();
        if self.feed.max_scroll() - placed > 0.5 && self.feed.is_stuck() {
            self.feed.jump_to_latest();
            self.feed.scroll_to(placed);
        }
    }

    pub fn copy_answer(&self, i: usize) -> Option<String> {
        let Row::Copy { start } = self.rows.get(i)?.row else { return None; };
        Some(self.safe_text(&self.rows[start..i].iter().filter_map(|entry| match &entry.row {
            Row::Answer { text, .. } => Some(super::visible_text(text)),
            _ => None,
        }).collect::<Vec<_>>().join("\n\n")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revealing_pending_approval_within_slop_detaches_the_feed() {
        let mut log = Log::default();
        log.feed.set_view(100.0);
        let (approval, _) = approval_event("Review", tools::Approve {
            report_after: false, account: None, html_links: None, html_link_count: None, name: "send_message", details: None,
            confirm_label: None, always: true, danger: true,
        });
        log.event(approval, None);
        log.feed.set_height(0, 115.0);
        let next = log.push(Row::UndoHistory);
        log.feed.set_height(next, 20.0);
        let end = log.feed.scroll();
        log.reveal_pending();
        assert!(log.feed.scroll() < end);
        assert!(!log.feed.is_stuck());
        let revealed = log.feed.scroll();
        log.feed.set_tail(32.0);
        assert_eq!(log.feed.scroll(), revealed);
        log.scroll_for_focus(|feed| { feed.scroll_to(revealed + 10.0); });
        assert_eq!(log.feed.scroll(), revealed + 10.0);
        assert!(!log.feed.is_stuck());
    }

    #[test]
    fn wheel_key_and_thumb_detach_inside_the_old_slop_through_completion() {
        for input in ["wheel", "key", "thumb"] {
            let mut log = Log::default();
            log.feed.set_view(125.0);
            for _ in 0..4 {
                let row = log.push(Row::User { text: "old".into(), passage: String::new() });
                log.feed.set_height(row, 60.0);
            }
            log.event(AnswerEvent::Text("growing".into()), None);
            let tail = log.streaming.unwrap();
            log.feed.set_height(tail, 220.0);
            log.feed.set_tail(20.0);
            assert!(log.feed.is_stuck());
            let last = log.feed.scroll();
            match input {
                "wheel" => {
                    let mut view = mdshared_ui::seltext::rich::RichView::new();
                    let wheel = view.wheel(&mdshared_ui::seltext::rich::Flow::new(1.0, &[]), 0.0, 0.0, 0.0, 10.0, false);
                    log.feed.scroll_by(-f64::from(wheel.rest.1));
                }
                "key" => { log.feed.scroll_by(-32.0); }
                _ => {
                    let (track, thumb) = log.feed.thumb(Rect::new(0.0, 0.0, 350.0, 125.0)).unwrap();
                    let y = thumb.y - (track.h - thumb.h) * 10.0 / log.feed.max_scroll() as f32;
                    let to = mdshared_ui::scroll::offset_for_thumb(track, thumb.h, y, log.feed.content() as f32, log.feed.view());
                    log.feed.scroll_to(f64::from(to));
                }
            }
            assert!(last - log.feed.scroll() > 0.5 && last - log.feed.scroll() < 120.0, "{input}");
            let anchor = log.feed.visible().start;
            let offset = log.feed.scroll() - log.feed.top(anchor);
            assert!(!log.feed.is_stuck(), "{input}");
            log.event(AnswerEvent::Text(" another chunk".into()), None);
            log.feed.set_height(tail, 268.0);
            log.event(AnswerEvent::Done, None);
            log.feed.set_height(log.rows.len() - 1, 23.0);
            log.feed.set_tail(0.0);
            assert_eq!(log.feed.visible().start, anchor);
            assert!((log.feed.scroll() - log.feed.top(anchor) - offset).abs() <= 0.5, "{input}");
            log.feed.jump_to_latest();
            assert!(log.feed.is_stuck());
            log.feed.scroll_by(-10.0);
            assert!(!log.feed.is_stuck());
            log.feed.set_view(2000.0);
            assert!(log.feed.is_stuck());
        }
    }

    #[test]
    fn the_feed_follows_streaming_and_holds_a_focused_row_in_place() {
        let mut log = Log::default();
        log.feed.set_view(300.0);
        for _ in 0..3 { log.push(Row::User { text: "Fixture".into(), passage: String::new() }); }
        for i in 0..3 { log.feed.set_height(i, 200.0); }
        log.event(AnswerEvent::Text("Streaming".into()), None);
        log.feed.set_height(3, 60.0);
        assert_eq!(log.feed.scroll(), log.feed.max_scroll());
        let y = log.feed.top(3) - log.feed.scroll();
        log.feed.set_focus_item(Some(3));
        log.feed.set_height(3, 260.0);
        assert_eq!(log.feed.top(3) - log.feed.scroll(), y);
        assert!(!log.feed.is_stuck());
    }

    #[test]
    fn keyboard_refocus_reveals_the_pending_card_without_answering_it() {
        let (event, reply) = approval_event("Send", tools::Approve {
            report_after: false, account: None, html_links: None, html_link_count: None, name: "send_message", details: None, confirm_label: None, always: true, danger: true,
        });
        let mut log = Log::default();
        log.event(event, None);
        log.feed.set_view(300.0);
        log.feed.set_height(0, 350.0);
        let next = log.push(Row::User { text: "Later".into(), passage: String::new() });
        log.feed.set_height(next, 600.0);
        assert!(log.feed.scroll() > log.feed.top(0));
        log.reveal_pending();
        assert_eq!(log.feed.scroll(), log.feed.top(0) + 54.0);
        assert_eq!(log.pending, Some(0));
        assert_eq!(reply.unwrap().try_recv(), Err(mpsc::TryRecvError::Empty));
    }

    #[test]
    fn streaming_updates_only_the_current_segment_and_steps_toggle() {
        let mut log = Log::default();
        log.event(AnswerEvent::Text("One".into()), None);
        log.dirty = None;
        log.event(AnswerEvent::Text(" two".into()), None);
        assert_eq!(log.rows.len(), 1);
        assert_eq!(log.dirty, Some(0));
        assert!(matches!(&log.rows[0].row, Row::Answer { text, .. } if text == "One two"));
        let call = ai::ToolCall { name: "search_mail".into(), id: "call".into(), args: json!({"query":"two"}), invalid: false };
        log.event(AnswerEvent::Step { call, result: tools::Outcome::ok("Found it") }, None);
        assert!(matches!(log.rows[1].row, Row::Step { expanded: false, .. }));
        log.toggle(1);
        assert!(matches!(log.rows[1].row, Row::Step { expanded: true, .. }));
        log.toggle(1);
        assert!(matches!(log.rows[1].row, Row::Step { expanded: false, .. }));
        log.event(AnswerEvent::TurnStart, None);
        log.event(AnswerEvent::Text(" ".into()), None);
        log.event(AnswerEvent::TurnStart, None);
        log.event(AnswerEvent::Text("Three".into()), None);
        log.event(AnswerEvent::Done, None);
        assert_eq!(log.copy_answer(3).unwrap(), "One two\n\nThree");
    }
}
