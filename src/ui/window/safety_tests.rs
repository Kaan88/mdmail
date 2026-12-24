//! Nothing destructive or hard to reverse happens at one gesture: each such command either asks
//! first (the Ask dialog) or leaves an Undo on its toast. The table names every one and the line of
//! the window that gives it its net; a command added without one has to be added here, with its net.

use super::*;
use super::folder_menu::Ask;
use std::path::Path;

/// How a command is made safe.
#[derive(Clone, Copy, Debug)]
enum Net { Confirm, Undo, Dirty }

/// One destructive command: what it is, where its handler is (`file`, the text that starts it) and
/// what that handler has to contain: the question it opens or the Undo it offers.
struct Row { command: &'static str, net: Net, file: &'static str, anchor: &'static str, must: &'static str }

const TABLE: &[Row] = &[
    Row { command: "Contacts: merge duplicates (one set or all)", net: Net::Confirm, file: "contacts_view.rs", anchor: "fn contacts_show_merge", must: "Ask::MergeContacts" },
    Row { command: "Contacts: delete a contact", net: Net::Confirm, file: "contacts_view.rs", anchor: "Act::Delete(id) =>", must: "Ask::Contact" },
    Row { command: "Calendar: drag an event to a new time", net: Net::Undo, file: "calendar_view.rs", anchor: "fn cal_write(", must: "UndoOp::CalendarMove" },
    Row { command: "Tasks: tick off a repeating task", net: Net::Undo, file: "calendar_view.rs", anchor: "fn task_tick_undo(", must: "UndoOp::TaskReopen" },
    Row { command: "Calendar: delete an event", net: Net::Confirm, file: "../calendar_page.rs", anchor: "pub fn ask_delete", must: "Ask::Delete" },
    Row { command: "Calendar: unsubscribe from a calendar", net: Net::Confirm, file: "../calendar_page.rs", anchor: "CtxAct::SubRemove(id) =>", must: "Ask::Unsubscribe" },
    Row { command: "Folders: drag a folder in the tree", net: Net::Undo, file: "folder_menu.rs", anchor: "fn reorder_folder", must: "folder_write_undoable" },
    Row { command: "Folders: Move to (the picker)", net: Net::Undo, file: "folder_menu.rs", anchor: "fn move_folder", must: "folder_write_undoable" },
    Row { command: "Folders: delete a folder", net: Net::Confirm, file: "folder_menu.rs", anchor: "FCmd::Delete(id) =>", must: "Ask::Delete" },
    Row { command: "Files: move by drag or the picker", net: Net::Undo, file: "files_view.rs", anchor: "fn files_move_many", must: "UndoOp::FilesMove" },
    Row { command: "Files: delete", net: Net::Confirm, file: "files_view.rs", anchor: "Ask::Files(items)", must: "Ask::Files" },
    Row { command: "Settings: reset all", net: Net::Confirm, file: "settings_view.rs", anchor: "\"backup.reset\" =>", must: "Ask::SettingsReset" },
    Row { command: "Settings: import", net: Net::Confirm, file: "settings_view.rs", anchor: "\"backup.import\" =>", must: "Ask::SettingsImport" },
    Row { command: "Event editor: Esc or Cancel with changes", net: Net::Dirty, file: "../calendar_page.rs", anchor: "EdAct::Close if", must: "Act::CloseEditor" },
    Row { command: "Contact editor: Esc or Cancel with changes", net: Net::Dirty, file: "../contacts_page.rs", anchor: "fn cancel_edit", must: "Act::CloseEditor" },
    Row { command: "Either editor's close reaches the Save, Discard, Cancel question", net: Net::Dirty, file: "calendar_view.rs", anchor: "Act::CloseEditor =>", must: "ask_close_editor" },
];

fn read(file: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/window").join(file);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())).replace("\r\n", "\n")
}

/// The handler: from the anchor to the next item at the same level (or a few lines for a match arm).
fn handler(text: &str, anchor: &str) -> String {
    let at = text.find(anchor).unwrap_or_else(|| panic!("the handler `{anchor}` is gone: update the table"));
    let rest = &text[at..];
    let end = rest[anchor.len()..].find("\n    fn ").or_else(|| rest[anchor.len()..].find("\n    pub")).map_or(rest.len(), |e| e + anchor.len());
    rest[..end.min(2500)].to_string()
}

#[test]
fn every_destructive_command_asks_or_offers_undo() {
    for row in TABLE {
        let body = handler(&read(row.file), row.anchor);
        assert!(body.contains(row.must), "{} ({:?}): its handler `{}` no longer contains `{}`", row.command, row.net, row.anchor, row.must);
    }
    assert!(TABLE.iter().any(|r| matches!(r.net, Net::Confirm)) && TABLE.iter().any(|r| matches!(r.net, Net::Undo)) && TABLE.iter().any(|r| matches!(r.net, Net::Dirty)));
}

#[test]
fn the_merge_runs_only_after_its_question_is_answered_yes() {
    // the one call of the merge itself is the dialog's Yes
    let mut calls = 0;
    for file in ["contacts_view.rs", "folder_menu.rs", "dock.rs", "overlays.rs", "toasts.rs", "../window.rs"] {
        calls += read(file).matches(".contacts_merge(").count();
    }
    assert_eq!(calls, 1, "contacts_merge is reached from the confirm dialog only");
    assert!(read("folder_menu.rs").contains("Ask::MergeContacts { sets, skipped } => self.contacts_merge(cx, sets, skipped)"));
}

#[test]
fn a_drags_undo_belongs_to_its_account_and_says_undo() {
    let sh = Shell::new(true);
    let moved = chrono::NaiveDate::from_ymd_opt(2040, 2, 7).unwrap().and_hms_opt(9, 0, 0).unwrap();
    for op in [
        UndoOp::CalendarMove { id: "e".into(), to: moved, all_day: false, scope: 2 },
        UndoOp::CalendarRsvp { id: "e".into(), rid: None, scope: 2, pid: "p1".into(), status: "needs-action".into(), note: None, expected_status: "accepted".into(), expected_note: String::new() },
        UndoOp::FolderOrder(vec![("f".into(), json!({"parentId": null, "sortOrder": 3}))]),
        UndoOp::FilesMove(vec![("acc".into(), json!({"update": {"n": {"parentId": null}}}))]),
        UndoOp::TaskReopen { id: "t".into(), rid: "2040-02-07T09:00:00".into() },
    ] {
        let line = Status::success("Moved").with_action(sh.undo_action(op));
        assert_eq!(line.action().map(StatusAction::label), Some("Undo"));
        assert!(matches!(line.action(), Some(StatusAction::Undo { login, .. }) if *login == sh.retry_login()));
    }
}

#[test]
fn the_merge_question_names_what_is_lost() {
    let sh = Shell::new(true);
    let cards = [json!({"id":"a"}), json!({"id":"b"})];
    let review = super::contacts_view::MergeReview::new(crate::contact_merge::Selection {
        ids: vec!["a".into(), "b".into()], name_from: None
    }, &cards, 0).unwrap();
    let (title, text, yes) = sh.ask_words(&Ask::MergeContacts { sets: vec![review.clone(); 3], skipped: vec![] });
    assert_eq!(title, "Merge 3 sets of duplicate contacts?");
    assert!(text.contains("cannot be undone"));
    assert_eq!(yes, "Merge");
    let (one, ..) = sh.ask_words(&Ask::MergeContacts { sets: vec![review], skipped: vec![] });
    assert_eq!(one, "Merge these 2 contacts?");
}

#[test]
fn pr68_2_confirmation_names_the_survivor_and_each_deletion() {
    let sh = Shell::new(true);
    crate::contacts::install(
        vec![json!({"id":"work","name":"Work"}), json!({"id":"personal","name":"Personal"})],
        vec![
            json!({"id":"original","name":{"full":"Ada Fernwood"},"emails":{"e":{"address":"ada@home.example"},"own":{"address":"ada@work.example"}},"addressBookIds":{"work":true}}),
            json!({"id":"extra","name":{"full":"Ada Fernwood"},"emails":{"e":{"address":"ada@home.example"}},"addressBookIds":{"personal":true}}),
            json!({"id":"old","name":{"full":"Ada Fernwood"},"emails":{"e":{"address":"ada@old.example"}},"addressBookIds":{"work":true}}),
        ],
    );
    let selection = crate::contact_merge::Selection { ids: vec!["original".into(), "extra".into(), "old".into()], name_from: None };
    let cards: Vec<_> = selection.ids.iter().map(|id| crate::contacts::card(id).unwrap()).collect();
    let keep = crate::contacts_x::review_merges(None, &[(&cards, None)], &[]).remove(0).unwrap();
    let review = super::contacts_view::MergeReview::new(selection, &cards, keep).unwrap();
    let (_, body, _) = sh.ask_words(&Ask::MergeContacts { sets: vec![review], skipped: vec![] });
    assert!(body.contains("Keep: Ada Fernwood · ada@work.example · Work"), "{body}");
    assert!(body.contains("Delete: Ada Fernwood · ada@home.example · Personal"), "{body}");
    assert!(body.contains("Delete: Ada Fernwood · ada@old.example · Work"), "{body}");
}

#[test]
fn pr68_r4_2_same_printed_name_exposes_the_distinct_component_roles() {
    let mut cards = crate::vcard::parse(concat!(
        "BEGIN:VCARD\nVERSION:4.0\nFN:Alex Morgan Jr.\nEMAIL:alex@example.test\nEND:VCARD\n",
        "BEGIN:VCARD\nVERSION:4.0\nFN:Alex Morgan Jr.\nN:Morgan;Alex;;;Jr.\nEMAIL:alex@example.test\nEND:VCARD\n",
    ));
    cards[0]["id"] = json!("plain");
    cards[1]["id"] = json!("structured");
    let labels = crate::contacts_x::duplicate_labels(&cards);
    assert!(labels[0].confirmation_line().contains("Surname: Morgan Jr."));
    assert!(labels[1].confirmation_line().contains("Surname: Morgan · Suffix: Jr."));
    assert!(!labels[0].preferred_name);
    assert!(labels[1].preferred_name);
    let selection = crate::contact_merge::Selection {
        ids: vec!["plain".into(), "structured".into()], name_from: Some("structured".into()),
    };
    let review = super::contacts_view::MergeReview::new(selection, &cards, 0).unwrap();
    assert!(review.summary.lines().next().unwrap().contains("Suffix: Jr."));
    let (updates, _) = crate::contacts_x::merge_plan(&cards, &[], Some("structured")).unwrap().unwrap();
    assert_eq!(updates["plain"]["name"]["components"][2]["kind"], "generation");
    let mut survivor = cards[0].clone();
    survivor["name"] = updates["plain"]["name"].clone();
    assert!(crate::vcard::generate(&[survivor]).contains("N:Morgan;Alex;;;Jr."));
}

#[test]
fn pr68_r4_6_duplicate_labels_use_visible_differences_before_card_ids() {
    let card = |id, nickname| json!({"id":id,"name":{"full":"Max Frost"},
        "nicknames":{"n":{"name":nickname}}});
    let cards = [card("one", "Maxie"), card("two", "Frosty")];
    let selection = crate::contact_merge::Selection { ids: vec!["one".into(), "two".into()], name_from: None };
    let review = super::contacts_view::MergeReview::new(selection, &cards, 0).unwrap();
    assert!(review.summary.contains("Nickname: Maxie"), "{}", review.summary);
    assert!(review.summary.contains("Nickname: Frosty"), "{}", review.summary);
    assert!(!review.summary.contains("Card "));
    let mut cards = [card("one", "Maxie"), card("two", "Maxie")];
    cards[0]["notes"] = json!({"n":{"note":"Coaches tennis"}});
    let labels = crate::contacts_x::duplicate_labels(&cards);
    assert!(labels[0].confirmation_line().contains("Coaches tennis"));
    assert!(labels[1].confirmation_line().contains("No note"));
    assert!(!labels.iter().any(|label| label.confirmation_line().contains("Card ")));
}

#[test]
fn pr68_r3_4_confirmation_identifies_the_chosen_structured_name() {
    let card = |id, suffix| json!({"id":id, "name":{"full":"Robin Lake","components":[
        {"kind":"title","value":"Dr."},{"kind":"given","value":"Robin"},
        {"kind":"surname","value":"Lake"},{"kind":"generation","value":suffix}
    ]}});
    let cards = [card("jr", "Jr."), card("sr", "Sr.")];
    let selection = crate::contact_merge::Selection { ids: vec!["jr".into(), "sr".into()], name_from: Some("sr".into()) };
    let review = super::contacts_view::MergeReview::new(selection, &cards, 0).unwrap();
    assert!(review.summary.contains("Name to keep: Robin Lake (Dr. Robin Lake Sr.)"), "{}", review.summary);
    assert!(review.summary.contains("Keep: Robin Lake (Dr. Robin Lake Jr.)"), "{}", review.summary);
}

#[test]
fn pr68_r3_2_same_book_phone_duplicates_have_distinct_labels() {
    crate::contacts::install(vec![json!({"id":"w","name":"Work"})], vec![]);
    let card = |id, phone| json!({"id":id,"name":{"full":"Lee Park"},
        "addressBookIds":{"w":true},"phones":{"p":{"number":phone}}});
    let cards = [card("a", "+1 555 0101"), card("b", "+1 555 0102")];
    let selection = crate::contact_merge::Selection { ids: vec!["a".into(), "b".into()], name_from: None };
    let review = super::contacts_view::MergeReview::new(selection, &cards, 0).unwrap();
    assert!(review.summary.contains("Keep: Lee Park · +1 555 0101 · Work"), "{}", review.summary);
    assert!(review.summary.contains("Delete: Lee Park · +1 555 0102 · Work"), "{}", review.summary);
    let identical = [card("a", "+1 555 0101"), card("b", "+1 555 0101")];
    let labels = crate::contacts_x::duplicate_labels(&identical);
    assert!(labels[0].confirmation_line().contains("Card a"));
    assert!(labels[1].confirmation_line().contains("Card b"));
}

#[test]
fn a_changed_contact_editor_asks_before_it_closes_and_a_clean_one_does_not() {
    use crate::ui::contacts_page::{Act, Mode, Page};
    use mdshared_ui::keys::{KeyName, Mods};
    let mut p = Page::new();
    p.start_new();
    assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::Redraw);
    assert!(!p.editing(), "nothing typed: Esc closes it");
    p.start_new();
    let Mode::Edit(editor) = &mut p.mode else { panic!("no editor") };
    editor.notes.set_text("Typed and not saved");
    assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::CloseEditor);
    assert!(p.editing(), "the changes are still there until the question is answered");
}

#[test]
fn a_changed_event_editor_asks_before_it_closes_and_a_clean_one_does_not() {
    use crate::ui::calendar_page::Act;
    use mdshared_ui::keys::{KeyName, Mods};
    let sh = Shell::new(true);
    let start = chrono::NaiveDate::from_ymd_opt(2040, 2, 7).unwrap().and_hms_opt(9, 0, 0).unwrap();
    let event = json!({"id":"e","uid":"e","title":"Old","start":"2040-02-07T09:00:00","duration":"PT1H","calendarIds":{"calendar":true}});
    let make = || crate::ui::calendar_editor::Editor::edit(event.clone(), "e".into(), None, &[json!({"id":"calendar","name":"Calendar"})], vec![]);
    let _ = start;
    let mut page = sh.cal_new_page();
    page.editor = Some(make());
    let a = page.key(&KeyName::Escape, Mods::default(), None);
    assert!(matches!(a, Act::Redraw | Act::None), "{a:?}");
    assert!(page.editor.is_none(), "nothing changed: Esc closes it");
    let mut changed = make();
    changed.set_title("Edited");
    page.editor = Some(changed);
    assert!(matches!(page.key(&KeyName::Escape, Mods::default(), None), Act::CloseEditor));
    assert!(page.editor.is_some(), "the changes are still there until the question is answered");
}

#[test]
fn the_selection_bar_names_what_the_button_will_do() {
    use super::list_head::SelAct;
    assert_eq!(SelAct::Spam.label_for(true, false), "Report spam");
    assert_eq!(SelAct::Spam.label_for(true, true), "Not spam", "in Junk the button is Not spam");
    assert_eq!(SelAct::Read.label_for(true, false), "Mark as read");
    assert_eq!(SelAct::Read.label_for(false, false), "Mark as unread", "all read: the button marks unread");
    assert_eq!(SelAct::Archive.label_for(false, true), "Archive");
}

#[test]
fn a_folder_drops_undo_writes_back_only_what_the_drop_changed() {
    let boxes = [json!({"id": "a", "parentId": null, "sortOrder": 1}), json!({"id": "b", "parentId": "a", "sortOrder": 2})];
    let patches = [("b".to_string(), json!({"parentId": null})), ("a".to_string(), json!({"sortOrder": 5}))];
    let back = super::folder_menu::old_places(&boxes, &patches);
    assert_eq!(back, vec![("b".to_string(), json!({"parentId": "a"})), ("a".to_string(), json!({"sortOrder": 1}))]);
}

#[test]
fn the_reset_question_names_what_happens_and_keeps_both_buttons() {
    let sh = Shell::new(true);
    let (title, text, yes) = sh.ask_words(&Ask::SettingsReset);
    assert_eq!(title, "Reset all settings?");
    assert!(text.contains("restores the defaults") && text.contains("turns Settings sync back on"), "{text}");
    assert!(text.contains("Other devices can receive the defaults"), "{text}");
    assert_eq!((yes, Ask::SettingsReset.cancel_label()), ("Reset", "Cancel"));
}

#[test]
fn every_conversation_answer_uses_the_guarded_loader() {
    // A second continuation in card_loaded bypasses focus, selection and composer guards.
    let source = include_str!("thread_web.rs");
    let handler = source.split_once("fn card_answer_id(").unwrap().1.split_once("\n    }").unwrap().0;
    assert!(!source.contains("rx.cards.then"));
    assert!(handler.contains("self.load_and_answer(cx, kind,"));
    assert!(!handler.contains("self.compose_answer("));
}

#[test]
fn the_drop_caption_and_highlight_check_folder_membership() {
    let code = include_str!("folder_menu.rs");
    for method in ["fn folded_mail_drop_label(", "fn drop_lit("] {
        let body = code.split_once(method).unwrap().1.split_once("\n    }").unwrap().0;
        assert!(body.contains("can_move_to_folder("));
    }
}
