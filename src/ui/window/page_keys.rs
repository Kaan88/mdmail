//! The keyboard of a page under a popup: whenever a popup, a menu, the palette or a dialog opens
//! while a page (the open message, a conversation card, the Files preview) has the keyboard,
//! the keyboard comes back to the window, so the popup's keys (Ctrl+V into the palette's box,
//! typing, Enter) are never the page's. When the last one goes, the page gets the keyboard back
//! only if it had it, the very same page still shows (the same message, the same show) and the
//! window's own focus is where it was before the popup opened.
//!
//! A page's own menu and Copy code's preview hand the keyboard back themselves (`body_ctx.rs`,
//! `reader_actions.rs`): they take it out of the page before this looks, so this leaves them be.
//! A background (automation) window never moves the keyboard (`ui::background`). Only Windows
//! says which page has the keyboard (`MailWeb::has_keyboard`); elsewhere this does nothing.
use super::*;
use crate::ui::body_menu::BodyPage;
use crate::ui::webview::MailWeb;

/// The guard's state: the page whose keyboard a popup took, until the popups are gone.
#[derive(Debug)]
pub(super) struct KeyGuard<K> {
    taken: Option<K>,
}

impl<K> Default for KeyGuard<K> {
    fn default() -> Self { Self { taken: None } }
}

/// What to do after an event.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum KeyStep<K> {
    Nothing,
    /// The keyboard out of this page, back to the window.
    TakeBack(K),
    /// The keyboard into this page again.
    GiveBack(K),
}

impl<K: Clone> KeyGuard<K> {
    /// A popup took a page's keyboard and has not given it back yet.
    pub(super) fn waiting(&self) -> bool { self.taken.is_some() }

    /// After an event: `over` something lies over the pages that takes the keyboard (a popup,
    /// a menu, the palette, a dialog); `holder` the page that has the keyboard now (with what
    /// makes it that page: its show and the window's focus before the popup); `still` whether
    /// a page taken from is still that page, the window's focus still where it was.
    pub(super) fn step(&mut self, over: bool, holder: Option<K>, still: impl FnOnce(&K) -> bool) -> KeyStep<K> {
        if over {
            let Some(h) = holder else { return KeyStep::Nothing };
            // the first page taken from is the one that gets it back
            if self.taken.is_none() { self.taken = Some(h.clone()); }
            return KeyStep::TakeBack(h);
        }
        match self.taken.take() {
            // a page has the keyboard already (a click into one closed the popup): its own
            Some(k) if holder.is_none() && still(&k) => KeyStep::GiveBack(k),
            _ => KeyStep::Nothing,
        }
    }
}

/// A page that can have the keyboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum KeyPage {
    Reader,
    Card(String),
    /// A card page of the pool with no card (by its tag): its keyboard is taken back, never given
    /// back (it shows nothing).
    Spare(u32),
    Files,
}

/// A page that had the keyboard: the page, its show then, and the window's focus before the popup.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Holder { page: KeyPage, show: Option<u64>, focus: Option<Fid> }

impl Shell {
    /// Something over the pages that takes the keyboard: a popup, a menu, the palette or a dialog.
    fn keys_over_pages(&self) -> bool {
        self.popups().any() || self.modal_open() || self.cal_modal()
    }

    fn key_page_web(&self, page: &KeyPage) -> Option<&MailWeb> {
        match page {
            KeyPage::Reader => self.web.as_ref(),
            KeyPage::Card(id) => self.card_page_web(id),
            KeyPage::Spare(tag) => self.card_web_of(*tag),
            KeyPage::Files => self.files_web(),
        }
    }

    /// The show a page is on now: the open message's or the card's latest show on screen, the
    /// Files preview's file.
    fn key_page_show(&self, page: &KeyPage) -> Option<u64> {
        match page {
            KeyPage::Reader => self.body_page_show(&BodyPage::Reader),
            KeyPage::Card(id) => self.body_page_show(&BodyPage::Card(id.clone())),
            KeyPage::Spare(_) => None,
            KeyPage::Files => self.files_preview_shown_seq(),
        }
    }

    /// Whether the page is in the window's view now (shown, or parked under the popup that is
    /// going: the windowed fallback parks a page under a popup, so its place is not asked).
    fn key_page_here(&self, page: &KeyPage) -> bool {
        let mail = self.view == RailItem::Mail && self.reader_shown();
        match page {
            KeyPage::Reader => mail && self.reader.html && self.reader.web_slot().is_some(),
            KeyPage::Card(id) => mail && self.card_is_here(id),
            KeyPage::Spare(_) => false,
            KeyPage::Files => true,
        }
    }

    /// The page with the keyboard now, if any.
    fn page_with_keyboard(&self) -> Option<KeyPage> {
        if self.web.as_ref().is_some_and(MailWeb::has_keyboard) { return Some(KeyPage::Reader); }
        if let Some((tag, owner)) = self.card_with_keyboard() { return Some(owner.map_or(KeyPage::Spare(tag), KeyPage::Card)); }
        if self.files_web().is_some_and(MailWeb::has_keyboard) { return Some(KeyPage::Files); }
        None
    }

    /// After every event (`after`): a popup that opened over a page with the keyboard takes it
    /// back to the window; the page gets it again when the popups are gone (the module's rules).
    pub(super) fn page_keys_after(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.background { return; }
        let over = self.keys_over_pages();
        if !over && !self.rx.page_keys.waiting() {
            // the window's focus with nothing over the pages: what a page taken from comes back to
            self.rx.keys_focus = self.focus.focused();
            return;
        }
        let before = self.rx.keys_focus;
        let holder = self.page_with_keyboard().map(|page| Holder { show: self.key_page_show(&page), page, focus: before });
        let (focused, now) = (cx.focused(), self.focus.focused());
        let mut guard = std::mem::take(&mut self.rx.page_keys);
        let step = guard.step(over, holder, |k| focused && now == k.focus && k.show.is_some() && self.key_page_show(&k.page) == k.show && self.key_page_here(&k.page));
        self.rx.page_keys = guard;
        match step {
            KeyStep::TakeBack(k) => if let Some(w) = self.key_page_web(&k.page) { w.focus(false); self.rx.web_focus = false; },
            KeyStep::GiveBack(k) => if let Some(w) = self.key_page_web(&k.page) { w.focus(true); },
            KeyStep::Nothing => {}
        }
        if !over { self.rx.keys_focus = self.focus.focused(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (page, show)
    type K = (&'static str, u64);

    #[test]
    fn a_popup_over_a_page_with_the_keyboard_takes_it_and_gives_it_back() {
        let mut g: KeyGuard<K> = KeyGuard::default();
        // nothing open: nothing done, whoever has the keyboard
        assert_eq!(g.step(false, Some(("reader", 1)), |_| true), KeyStep::Nothing);
        // Ctrl+K in a field of the message: the palette opens, the keyboard comes back
        assert_eq!(g.step(true, Some(("reader", 1)), |_| true), KeyStep::TakeBack(("reader", 1)));
        assert!(g.waiting());
        // the palette stays open: the keyboard is the window's, nothing more to do
        assert_eq!(g.step(true, None, |_| true), KeyStep::Nothing);
        // Escape: the same page still shows, the window's focus as it was: back into it
        assert_eq!(g.step(false, None, |k| *k == ("reader", 1)), KeyStep::GiveBack(("reader", 1)));
        assert!(!g.waiting());
        assert_eq!(g.step(false, None, |_| true), KeyStep::Nothing, "given back once");
    }

    #[test]
    fn the_keyboard_stays_with_the_window_when_the_page_changed() {
        let mut g: KeyGuard<K> = KeyGuard::default();
        g.step(true, Some(("reader", 1)), |_| true);
        // a command of the palette opened another message (or moved the window's focus)
        assert_eq!(g.step(false, None, |_| false), KeyStep::Nothing);
        assert!(!g.waiting(), "forgotten");
        assert_eq!(g.step(false, None, |_| true), KeyStep::Nothing);
    }

    /// The keyboard goes back only into a page in the window's view: not the reader's or a
    /// card's once another view (or nothing open) shows there, never a spare card page.
    #[test]
    fn the_keyboard_goes_back_only_into_a_page_in_view() {
        let mut sh = Shell::new(true);
        sh.view = RailItem::Calendar;
        assert!(!sh.key_page_here(&KeyPage::Reader));
        assert!(!sh.key_page_here(&KeyPage::Card("c1".into())));
        sh.view = RailItem::Mail;
        assert!(!sh.key_page_here(&KeyPage::Reader), "nothing open: no page slot");
        assert!(!sh.key_page_here(&KeyPage::Spare(3)));
    }

    #[test]
    fn a_page_that_took_the_keyboard_itself_keeps_it() {
        let mut g: KeyGuard<K> = KeyGuard::default();
        g.step(true, Some(("card", 4)), |_| true);
        // a click into another page closed the popup: that page has it, nothing is moved
        assert_eq!(g.step(false, Some(("reader", 2)), |_| true), KeyStep::Nothing);
        assert!(!g.waiting());
    }

    #[test]
    fn the_first_page_taken_from_is_the_one_given_back() {
        let mut g: KeyGuard<K> = KeyGuard::default();
        g.step(true, Some(("card", 4)), |_| true);
        // the keyboard got into a page again under the popup (the window came back to the
        // front with the page's window focused): taken again, the first page remembered
        assert_eq!(g.step(true, Some(("reader", 2)), |_| true), KeyStep::TakeBack(("reader", 2)));
        assert_eq!(g.step(false, None, |_| true), KeyStep::GiveBack(("card", 4)));
    }

    #[test]
    fn a_page_without_the_keyboard_is_never_given_it() {
        let mut g: KeyGuard<K> = KeyGuard::default();
        // a dialog opened while the window had the keyboard (the list, the search box)
        assert_eq!(g.step(true, None, |_| true), KeyStep::Nothing);
        assert_eq!(g.step(false, None, |_| true), KeyStep::Nothing);
    }
}
