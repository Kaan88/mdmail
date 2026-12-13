//! Drafts set aside while the user goes on using the app: the rules, without the window.
//!
//! One composer is open at a time (`compose`, `autosave` and the editor's document are the open
//! composer's), but the app no longer locks around it. Opening another message under an inline
//! reply, a folder, the search, Compose, another reply or a draft first PARKS the open composer:
//! the whole composer (its fields, chips, priority, tags, quote and body) moves into a slot with
//! `compose`'s state and the editor's document, a save of its content to the server starts, and a
//! chip for it shows at the foot of the mail view. A click on the chip brings the composer back as
//! it was (parking the one open then); its close button takes the chip away once the server holds
//! the draft (it stays in Drafts).
//!
//! What may never happen is text lost. So a slot leaves the dock only when the server has its
//! content (`Save::Saved`): a close asked while the save runs waits for it, a failed save keeps
//! the chip (saying so) and is tried again on the next close or at quit, and quitting waits for
//! every slot as it waits for the open composer.

/// Where a parked draft's content stands with the server.
#[derive(Clone, Debug, PartialEq)]
pub enum Save {
    /// The server holds exactly this content (as draft `Snapshot::draft_id`).
    Saved,
    /// Our save of it runs.
    Saving,
    /// The open composer's autosave of generation `.0` was running when it was parked: its answer
    /// comes to the slot (and a save of the rest follows when the content moved on since).
    Waiting(u64),
    /// Not on the server yet (nothing ran).
    Unsaved,
    /// The device has an inline image whose upload will start when the draft is opened.
    NeedsOpening,
    /// The last save failed; the text is kept here and saved again on the next close or at quit.
    Failed(String),
}

impl Save {
    /// A save of the slot is on its way.
    pub fn busy(&self) -> bool { matches!(self, Save::Saving | Save::Waiting(_)) }
}

pub fn wait_for_inline_upload(pending: bool, uploading: bool, save: &mut Save) -> bool {
    if pending && !uploading { *save = Save::NeedsOpening; }
    pending
}

/// A synchronous parked save can refuse the quit. Its actionable status must survive.
pub fn quit_after_park(quitting: bool, plan: Quit) -> Option<Quit> { quitting.then_some(plan) }

#[cfg(test)]
#[test]
fn pr69_r6_25_parked_save_refusal_stops_quit_once() {
    let plan = Quit::WaitParked { close_blank: false };
    assert_eq!(quit_after_park(false, plan), None);
    assert_eq!(quit_after_park(true, plan), Some(plan));
}

#[cfg(test)]
#[test]
fn pr69_r6_28_inactive_pending_image_is_labeled_and_can_be_reopened() {
    let mut save = Save::Unsaved;
    assert!(wait_for_inline_upload(true, false, &mut save));
    assert_eq!(chip_note(&save), Some("Open to upload"));
    assert_eq!(on_resume(&save, &mut Then::Stay), Step::Now);
    let mut uploading = Save::Unsaved;
    assert!(wait_for_inline_upload(true, true, &mut uploading));
    assert_eq!(chip_note(&uploading), Some("Saving…"));
}

/// What the slot does once its save lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then { Stay, Resume, Close }

/// What a click asks of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Do it now.
    Now,
    /// Wait for the save in flight; the slot remembers what to do (`Then`).
    Later,
    /// Save the slot first (nothing is in flight); then do it.
    SaveFirst,
}

/// A click on the chip: the composer comes back now, or once the save in flight landed (the
/// composer then takes the draft id that save made, and no second draft is written).
pub fn on_resume(save: &Save, then: &mut Then) -> Step {
    if save.busy() { *then = Then::Resume; Step::Later } else { Step::Now }
}

/// The chip's close button: it goes only with its content on the server.
pub fn on_close(save: &Save, then: &mut Then) -> Step {
    match save {
        Save::Saved => Step::Now,
        Save::Saving | Save::Waiting(_) => { *then = Then::Close; Step::Later }
        Save::Unsaved | Save::NeedsOpening | Save::Failed(_) => { *then = Then::Close; Step::SaveFirst }
    }
}

/// A save of the slot landed (`ok`: the server holds `saved_key`; `key` is the slot's content).
/// Returns the slot's new state and what to do now. A failed save keeps the slot whatever was
/// asked: the chip says so and nothing goes.
pub fn on_saved(ok: Result<u64, String>, key: u64, then: Then) -> (Save, Then) {
    match ok {
        // the autosave in flight at parking time carried older content: the rest is saved next
        Ok(saved) if saved != key => (Save::Unsaved, then),
        Ok(_) => (Save::Saved, then),
        Err(e) => (Save::Failed(e), Then::Stay),
    }
}

/// How many slots a quit must still wait for (or save): every one the server does not hold.
pub fn quit_waits(slots: &[&Save]) -> usize { slots.iter().filter(|s| !matches!(s, Save::Saved)).count() }

/// The words on a chip: the subject, else what kind of message it is.
pub fn chip_label(subject: &str, title: &str) -> String {
    let s = subject.trim();
    if s.is_empty() { if title.is_empty() { "New message".into() } else { title.to_string() } } else { s.to_string() }
}

/// The note after a chip's label, while its content is not on the server.
pub fn chip_note(save: &Save) -> Option<&'static str> {
    match save {
        Save::Saved => None,
        Save::Saving | Save::Waiting(_) | Save::Unsaved => Some("Saving\u{2026}"),
        Save::NeedsOpening => Some("Open to upload"),
        Save::Failed(_) => Some("Not saved"),
    }
}

// ---------------- uploads that land after the composer moved ----------------

/// The composer an upload was started for, by the autosave generation it had then: a resumed
/// composer gets a new generation (`renames` holds old -> new, oldest first), so a file that was
/// still uploading follows it through every park and resume.
pub fn resolve_gen(renames: &[(u64, u64)], gen: u64) -> u64 {
    let mut g = gen;
    for (old, new) in renames { if *old == g { g = *new; } }
    g
}

/// A parked draft's content key once files were added to it: never the key a save already
/// carried, so the save in flight (if any) is followed by one with the files.
pub fn rekey(key: u64, blob_ids: &[String]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    blob_ids.hash(&mut h);
    let k = h.finish();
    if k == key { k.wrapping_add(1) } else { k }
}

// ---------------- quitting ----------------

/// The open composer as a quit sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Open { pub blank: bool, pub busy: bool }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuitDraft { Open(u64), Parked(u64) }

/// What a quit does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quit {
    /// Nothing to keep: quit now.
    Exit,
    /// Parked drafts are being saved; a blank composer that is open is closed first (it would
    /// otherwise hold the quit until it times out).
    WaitParked { close_blank: bool },
    /// The open composer is sending, saving or discarding: its end finishes the quit.
    WaitBusy,
    /// The open composer is saved (and closed), then the quit finishes.
    SaveOpen,
}

/// The quit's plan: `online` (anything can be saved), the open composer, how many parked drafts
/// the server lacks.
pub fn quit_plan(online: bool, open: Option<Open>, waits: usize) -> Quit {
    if !online { return Quit::Exit; }
    let keep = open.is_some_and(|o| !o.blank || o.busy);
    match open {
        _ if !keep && waits == 0 => Quit::Exit,
        _ if !keep => Quit::WaitParked { close_blank: open.is_some() },
        Some(o) if o.busy => Quit::WaitBusy,
        _ => Quit::SaveOpen,
    }
}

/// Whether a quit can end now: no composer open and every parked draft on the server.
pub fn quit_ready(composer_open: bool, waits: usize) -> bool { !composer_open && waits == 0 }

/// What a slot does once its save landed: save again, come back, leave the dock, or stay. While
/// quitting nothing comes back into a composer (it would hold the quit).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next { Resave, Resume, Close, Stay }

pub fn next_after_save(save: &Save, then: Then, quitting: bool) -> Next {
    match (save, then) {
        (Save::Unsaved, _) => Next::Resave,
        (Save::Saved, Then::Resume) if !quitting => Next::Resume,
        (Save::Saved, Then::Close) => Next::Close,
        _ => Next::Stay,
    }
}

/// What an account switch or sign-out says while parked drafts are not on the server: a failed
/// save that failed again is the user's to settle from its chip (there is no saying it will go).
pub fn switch_note(failed_again: bool) -> &'static str {
    if failed_again { "A draft could not be saved: open its chip to keep or discard it." } else { "A draft is still being saved. Try again in a moment." }
}

/// A save of the open composer carried content `saved`; the recovery store holds content
/// `written` for it (`has`: an entry exists). The entry goes when the save carried exactly that
/// content; when the user typed on after the entry was written, a newer entry follows anyway.
pub fn recovery_settled(saved: u64, written: u64, has: bool) -> bool { has && saved == written && written != 0 }

/// How the composer parked under a message comes back: under that message again when it is the
/// one open in the reading pane (`open_here`), else in the full composer (the message may be in
/// another folder, or gone).
pub fn back_inline(was_inline: bool, open_here: bool) -> bool { was_inline && open_here }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chip_resumes_now_or_after_its_save() {
        let mut then = Then::Stay;
        assert_eq!(on_resume(&Save::Saved, &mut then), Step::Now);
        assert_eq!(on_resume(&Save::Failed("x".into()), &mut then), Step::Now, "the text is in the slot");
        assert_eq!(then, Then::Stay);
        assert_eq!(on_resume(&Save::Saving, &mut then), Step::Later);
        assert_eq!(then, Then::Resume);
        let mut then = Then::Stay;
        assert_eq!(on_resume(&Save::Waiting(4), &mut then), Step::Later);
        assert_eq!(then, Then::Resume);
    }

    /// The close button never drops text the server does not have.
    #[test]
    fn a_chip_closes_only_once_the_server_has_it() {
        let mut then = Then::Stay;
        assert_eq!(on_close(&Save::Saved, &mut then), Step::Now);
        assert_eq!(on_close(&Save::Saving, &mut then), Step::Later);
        assert_eq!(then, Then::Close);
        let mut then = Then::Stay;
        assert_eq!(on_close(&Save::Unsaved, &mut then), Step::SaveFirst);
        assert_eq!(then, Then::Close);
        let mut then = Then::Stay;
        assert_eq!(on_close(&Save::Failed("offline".into()), &mut then), Step::SaveFirst);
        // the save fails again: the chip stays, and what was asked is forgotten
        let (s, then) = on_saved(Err("offline".into()), 7, then);
        assert_eq!(s, Save::Failed("offline".into()));
        assert_eq!(then, Then::Stay);
    }

    #[test]
    fn a_landed_save_settles_the_slot() {
        assert_eq!(on_saved(Ok(7), 7, Then::Close), (Save::Saved, Then::Close));
        assert_eq!(on_saved(Ok(7), 7, Then::Resume), (Save::Saved, Then::Resume));
        // the autosave in flight at parking carried older content: not saved yet
        assert_eq!(on_saved(Ok(6), 7, Then::Close), (Save::Unsaved, Then::Close));
    }

    #[test]
    fn quitting_waits_for_every_slot_the_server_lacks() {
        let a = Save::Saved; let b = Save::Saving; let c = Save::Failed("x".into()); let d = Save::Unsaved;
        assert_eq!(quit_waits(&[&a]), 0);
        assert_eq!(quit_waits(&[&a, &b, &c, &d]), 3);
    }

    /// A file still uploading when its composer was parked (and maybe resumed, and parked
    /// again) lands in whichever composer or slot holds that draft now.
    #[test]
    fn a_late_upload_follows_its_draft() {
        assert_eq!(resolve_gen(&[], 5), 5);
        // parked at 5, resumed as 9, parked, resumed as 12
        let renames = [(5, 9), (7, 8), (9, 12)];
        assert_eq!(resolve_gen(&renames, 5), 12);
        assert_eq!(resolve_gen(&renames, 7), 8);
        assert_eq!(resolve_gen(&renames, 3), 3);
        // the slot's key moves on, so the save in flight is followed by one with the file
        let k = rekey(41, &["b1".into()]);
        assert_ne!(k, 41);
        assert_eq!(on_saved(Ok(41), k, Then::Stay), (Save::Unsaved, Then::Stay));
        assert_ne!(rekey(k, &["b2".into()]), k);
        // a blank composer with a file on its way is not parked (closing it would drop the file)
    }

    /// The review's scenario 1: a reply parked (its save running), Ctrl+N opened a blank
    /// composer, then quit. The blank one is closed at once and the quit ends when the save lands.
    #[test]
    fn quit_with_a_parked_reply_and_a_blank_new_message() {
        let plan = quit_plan(true, Some(Open { blank: true, busy: false }), 1);
        assert_eq!(plan, Quit::WaitParked { close_blank: true });
        // closed: only the save is waited for
        assert!(!quit_ready(false, 1));
        assert!(quit_ready(false, 0));
        // nothing open, nothing parked: quit now; a busy composer finishes the quit itself
        assert_eq!(quit_plan(true, None, 0), Quit::Exit);
        assert_eq!(quit_plan(true, Some(Open { blank: true, busy: false }), 0), Quit::Exit);
        assert_eq!(quit_plan(true, Some(Open { blank: false, busy: true }), 2), Quit::WaitBusy);
        assert_eq!(quit_plan(true, Some(Open { blank: false, busy: false }), 0), Quit::SaveOpen);
        assert_eq!(quit_plan(false, Some(Open { blank: false, busy: false }), 3), Quit::Exit);
    }

    /// The review's scenario 2: a chip clicked while its save runs (it waits to come back), then
    /// quit. The landing save does not reopen the composer, so the quit can end.
    #[test]
    fn quit_after_clicking_a_saving_chip() {
        let mut then = Then::Stay;
        assert_eq!(on_resume(&Save::Saving, &mut then), Step::Later);
        let (save, then) = on_saved(Ok(7), 7, then);
        assert_eq!(next_after_save(&save, then, true), Next::Stay);
        assert!(quit_ready(false, 0));
        // not quitting: it comes back as asked
        assert_eq!(next_after_save(&save, then, false), Next::Resume);
        assert_eq!(next_after_save(&Save::Saved, Then::Close, true), Next::Close);
        assert_eq!(next_after_save(&Save::Unsaved, Then::Resume, true), Next::Resave);
    }

    /// The open composer's recovery entry goes when the save that lands carried what it holds,
    /// not one tick later: a crash in between must not offer a draft already in Drafts.
    #[test]
    fn a_landed_save_settles_the_recovery_entry_of_the_same_content() {
        assert!(recovery_settled(42, 42, true));
        // typed on after the entry was written: the newer entry stays until its own save
        assert!(!recovery_settled(41, 42, true));
        assert!(!recovery_settled(42, 42, false));
        assert!(!recovery_settled(0, 0, true));
    }

    #[test]
    fn a_switch_says_what_holds_it() {
        assert!(switch_note(true).contains("open its chip"));
        assert!(switch_note(false).contains("still being saved"));
    }

    #[test]
    fn chips_and_where_a_reply_comes_back() {
        assert_eq!(chip_label("  Re: Lunch  ", "Reply"), "Re: Lunch");
        assert_eq!(chip_label("", "Forward"), "Forward");
        assert_eq!(chip_label("", ""), "New message");
        assert_eq!(chip_note(&Save::Saved), None);
        assert_eq!(chip_note(&Save::Waiting(1)), Some("Saving\u{2026}"));
        assert_eq!(chip_note(&Save::Failed("x".into())), Some("Not saved"));
        assert!(back_inline(true, true));
        assert!(!back_inline(true, false));
        assert!(!back_inline(false, true));
    }
}
