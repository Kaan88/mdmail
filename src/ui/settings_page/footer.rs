//! Every Settings form's end (owner, 2026-12-17): one row with a secondary Cancel and then the
//! primary commit (Save, Create…) at its right, both Tab stops: the toolkit's footer
//! ([`RowControls::footer`]). Never a Cancel pill beside the commit, never a Cancel button
//! row under it.
//!
//! **One rule, for every page.** The pages build a form's end as two button rows, the commit
//! and then its Cancel (a button row whose caption is "Cancel", or whose key is a `….cancel`
//! one). When the rows are put in the form ([`join`], from `update_form_rows`), each such pair
//! becomes the commit's row alone, its footer remembering the Cancel's key and caption: a press
//! on the footer's Cancel is a press of that key, as the Cancel row's button was
//! ([`Page::footer_press`]); its commit is the row's own press, as before. Ctrl+S, the unsaved
//! question and the keyboard's way back to the last field go by the same keys as before.
//!
//! **Captions are never cut.** A commit whose footer does not fit its row whole (the toolkit
//! says so: [`Form::footer_fits`]) takes its short caption ([`short_caption`], its verb:
//! "Create" for "Create masked address", "Save" for "Save changes"), decided by measuring in the
//! form as it is laid out ([`Page::fit_footers`]), never by a guess from the window's size.
//!
//! **A footer is never disabled as a whole**: its Cancel must still answer. A page that
//! disables the commit (a credential without a name, a book being saved) has the row left
//! enabled; the reason is kept ([`Page::footer_held`]) and a press of the commit says it.

use super::*;

/// The caption that makes a button row a Cancel row.
pub(super) const CANCEL_TEXT: &str = "Cancel";

/// A form's footer: the commit row's key, and the Cancel row it took in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Footer {
    /// The commit row's key (the row that stays).
    pub commit: String,
    /// The Cancel row's key: what a press of the footer's Cancel presses.
    pub cancel: String,
    /// The Cancel row's caption.
    pub cancel_text: String,
}

/// What the footers' captions were measured for ([`Page::fit_footers`]).
#[derive(Clone, Debug, Default)]
pub(super) struct Fit {
    /// The form's column and the painter's scale they were measured at.
    pub at: Option<(f32, f32)>,
    /// The commits measured at `at` (a row on another of the form's pages waits until shown).
    pub decided: Vec<String>,
    /// The commits that take their short caption.
    pub short: Vec<String>,
}

/// Whether `row` is a form's Cancel row (the second of a commit and its Cancel).
pub(super) fn is_cancel(row: &SettingRow) -> bool {
    row.kind == "button" && (row.text == CANCEL_TEXT || row.key.ends_with(".cancel"))
}

/// A Cancel row with `key`, for a page whose form ends with its commit (it follows the commit).
pub(super) fn cancel_row(key: &str) -> SettingRow {
    row_of("button", key.into(), "", "", CANCEL_TEXT)
}

/// The rule: every button row immediately followed by a Cancel row ([`is_cancel`]) becomes one
/// footer row, the Cancel row taken out. The footers found, in order.
pub(super) fn join(rows: &mut Vec<SettingRow>) -> Vec<Footer> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < rows.len() {
        if rows[i].kind == "button" && !rows[i].key.is_empty() && !is_cancel(&rows[i]) && is_cancel(&rows[i + 1]) {
            let cancel = rows.remove(i + 1);
            out.push(Footer { commit: rows[i].key.clone(), cancel: cancel.key, cancel_text: cancel.text });
        }
        i += 1;
    }
    out
}

/// The verbs a commit's short caption keeps.
const VERBS: [&str; 5] = ["Save", "Create", "Add", "Change", "Use"];

/// A commit's caption for a narrow footer: its verb alone ("Create masked address" → "Create",
/// "Save changes" → "Save"), or a caption that asks first without its ellipsis ("Turn on…" →
/// "Turn on": its question still comes); `None` when it has nothing to leave out.
pub(super) fn short_caption(text: &str) -> Option<&str> {
    if let Some(asks) = text.strip_suffix('\u{2026}').filter(|t| !t.is_empty()) { return Some(asks); }
    let (verb, rest) = text.split_once(' ')?;
    (!rest.trim().is_empty()).then_some(())?;
    VERBS.iter().copied().find(|v| *v == verb)
}

impl Page {
    /// The footer whose commit row has `key`.
    pub(super) fn footer_of(&self, key: &str) -> Option<&Footer> {
        if key.is_empty() { return None; }
        self.footers.iter().find(|f| f.commit == key)
    }

    /// The row of the footer whose Cancel presses `cancel` (the Cancel row's key it took in):
    /// the automation's `settings press` of a Cancel key presses that footer's Cancel.
    pub(in crate::ui) fn footer_with_cancel(&self, cancel: &str) -> Option<usize> {
        let f = self.footers.iter().find(|f| !cancel.is_empty() && f.cancel == cancel)?;
        self.rows.iter().position(|r| r.key == f.commit)
    }

    /// Whether row `key` is a footer's commit row.
    pub(in crate::ui) fn footer_with_commit(&self, key: &str) -> bool { self.footer_of(key).is_some() }

    /// The controls of footer row `row`: its Cancel, then its commit's caption (short where the
    /// whole one did not fit: [`fit_footers`](Self::fit_footers)).
    pub(super) fn footer_controls(&self, row: &SettingRow) -> Option<RowControls> {
        let f = self.footer_of(&row.key)?;
        let caption = short_caption(&row.text).filter(|_| self.footer_short(&row.key)).unwrap_or(&row.text);
        Some(RowControls::footer(f.cancel_text.clone(), caption))
    }

    /// Whether footer `key`'s commit shows its short caption.
    pub(super) fn footer_short(&self, key: &str) -> bool {
        self.footer_fit.short.iter().any(|k| k == key)
    }

    /// Why footer `key`'s commit cannot act now, when its page disabled it.
    pub(super) fn footer_held(&self, key: &str) -> Option<&str> {
        self.footer_hold.iter().find(|(k, _)| k == key).map(|(_, why)| why.as_str())
    }

    /// Keeps every footer row enabled (its Cancel must answer): a reason a page gave its commit
    /// is kept for the commit's press ([`footer_press`](Self::footer_press)) and its painter.
    pub(super) fn hold_footers(&mut self) {
        self.footer_hold.clear();
        for i in 0..self.rows.len() {
            if self.footer_of(&self.rows[i].key).is_none() { continue; }
            let Some(id) = form_row(self.control_id(i), &self.rows[i]).and_then(|r| r.id()) else { continue };
            if let Some(why) = self.form.disabled_reason(id).map(str::to_owned) {
                self.form.set_disabled(id, None);
                self.footer_hold.push((self.rows[i].key.clone(), why));
            }
        }
    }

    /// Holds `why` for footer `key`'s commit alone (`None`: it can act), the other footers'
    /// reasons as they are; a commit that is no footer is disabled for `why` instead.
    pub(super) fn hold_footer(&mut self, key: &str, why: Option<String>) {
        let Some(i) = self.rows.iter().position(|row| row.key == key) else { return };
        let id = self.control_id(i);
        if self.footer_of(key).is_none() {
            self.form.set_disabled(id, why);
            return;
        }
        self.form.set_disabled(id, None);
        self.footer_hold.retain(|(k, _)| k != key);
        if let Some(why) = why { self.footer_hold.push((key.to_owned(), why)); }
    }

    /// A press on footer row `key`: its Cancel presses the Cancel row's key (as that row's own
    /// button did), its commit says why it cannot act when it is held, else goes on as the
    /// row's press (`None`).
    pub(super) fn footer_press(&mut self, key: &str, slot: Option<Slot>) -> Option<Act> {
        let f = self.footer_of(key)?.clone();
        if slot == Some(Slot::Cancel) {
            if let Some(act) = self.calendar_action(&f.cancel) { return Some(act); }
            if self.tab_id() == settings::page::VACATION {
                if let Some(act) = self.vacation_action(&f.cancel, None) { return Some(act); }
            }
            return Some(Act::Button(f.cancel));
        }
        self.footer_held(key).map(|why| Act::Say(why.to_owned()))
    }

    /// Gives each footer the caption that fits its row whole: the whole one, else its short one
    /// ([`short_caption`]), measured by the form as it is laid out in `body` (a footer on
    /// another of the form's pages is measured once it is shown). Measured again when the
    /// column or the scale changes.
    pub(super) fn fit_footers(&mut self, p: &mut Painter, body: Rect) {
        if self.footers.is_empty() { return; }
        let at = (self.form_width, p.scale);
        if self.footer_fit.at != Some(at) {
            let had_short = !self.footer_fit.short.is_empty();
            self.footer_fit = Fit { at: Some(at), ..Fit::default() };
            if had_short { self.apply_footer_controls(); }
        }
        let open: Vec<usize> = (0..self.rows.len()).filter(|&i| {
            let key = &self.rows[i].key;
            self.footer_of(key).is_some() && !self.footer_fit.decided.contains(key)
        }).collect();
        if open.is_empty() { return; }
        self.form.layout(p, body);
        let mut changed = false;
        for i in open {
            let Some(fi) = self.form_index(i) else { continue };
            let Some(id) = self.form.rows().get(fi).and_then(Row::id) else { continue };
            // not laid out, or on another of the form's pages: measured when it is shown
            if self.form.slot_rect(fi, Slot::Button).w <= 0.0 { continue; }
            let key = self.rows[i].key.clone();
            if !self.form.footer_fits(id) && short_caption(&self.rows[i].text).is_some() {
                self.footer_fit.short.push(key.clone());
                changed = true;
            }
            self.footer_fit.decided.push(key);
        }
        if changed { self.apply_footer_controls(); }
    }

    /// Sets every footer row's controls again (its caption changed).
    fn apply_footer_controls(&mut self) {
        for i in 0..self.rows.len() {
            let Some(controls) = self.footer_controls(&self.rows[i]) else { continue };
            if let Some(id) = form_row(self.control_id(i), &self.rows[i]).and_then(|r| r.id()) {
                self.form.show_with_controls(id, controls);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn button(key: &str, text: &str) -> SettingRow { row_of("button", key.into(), "", "", text) }

    #[test]
    fn a_commit_and_its_cancel_row_become_one_footer() {
        let mut rows = vec![button("x.save", "Save changes"), button("x.cancel", "Cancel"), button("y.new", "New"),
            button("rule.save", "Save filter"), button("rule.close", "Cancel"),
            // the address form's Cancel asking again keeps its key
            button("server.ident.save", "Add address"), button("server.ident.cancel", "Click again to discard what you typed")];
        let footers = join(&mut rows);
        assert_eq!(rows.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(), ["x.save", "y.new", "rule.save", "server.ident.save"]);
        assert_eq!(footers, [
            Footer { commit: "x.save".into(), cancel: "x.cancel".into(), cancel_text: "Cancel".into() },
            Footer { commit: "rule.save".into(), cancel: "rule.close".into(), cancel_text: "Cancel".into() },
            Footer { commit: "server.ident.save".into(), cancel: "server.ident.cancel".into(), cancel_text: "Click again to discard what you typed".into() },
        ]);
        // a lone Cancel row, or one after a heading, stays as it is
        let mut rows = vec![row_of("section", String::new(), "Message", "", ""), button("t.toggle", "Cancel")];
        assert!(join(&mut rows).is_empty());
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn a_short_caption_is_the_commits_verb() {
        assert_eq!(short_caption("Create masked address"), Some("Create"));
        assert_eq!(short_caption("Save changes"), Some("Save"));
        assert_eq!(short_caption("Save filter"), Some("Save"));
        assert_eq!(short_caption("Save template"), Some("Save"));
        assert_eq!(short_caption("Add address"), Some("Add"));
        assert_eq!(short_caption("Change password"), Some("Change"));
        assert_eq!(short_caption("Create"), None);
        assert_eq!(short_caption("Turn on\u{2026}"), Some("Turn on"));
        // Out of office's template picker (its footer at 520x480 and 200% text)
        assert_eq!(short_caption("Use template"), Some("Use"));
        assert_eq!(short_caption("Use"), None);
    }
}
