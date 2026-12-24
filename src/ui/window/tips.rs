//! The window's tooltip (`ui::tips` has the rule and the words): which control under the pointer
//! (or under the keyboard) has a tip, its timing (the toolkit's `tooltip::Tooltip`, woken by
//! `Timer::Tip`), and its drawing over everything but the dialogs and menus. Each screen says what
//! of it has a tip (`tip_at` of the calendar, contacts and files pages); the shell's own parts
//! (caption buttons, rail, folded strip, the list head, the reader toolbar, the composer's
//! footer, a toast's close button) are named here.

use super::*;
use crate::ui::tips::{self as tip, Cmd, BESIDE};
use mdshared_ui::tooltip::{Over, Tooltip};
use std::time::Instant;

/// The window's tooltip state.
pub(super) struct Tips {
    pub model: Tooltip<String>,
    /// The tip shown for the keyboard's place (its key), so a pointer move elsewhere leaves it.
    pub focus_key: Option<String>,
    /// A key came: `after` puts the tip on the control the keyboard is on now.
    pub after_key: bool,
    /// Which of the page's icon buttons the page-tools stop is on (`Fid::PageTools`).
    pub tool_at: usize,
    pub restore_tool: Option<String>,
}

impl Default for Tips {
    fn default() -> Tips { Tips { model: Tooltip::new().with_delay(tip::DELAY), focus_key: None, after_key: false, tool_at: 0, restore_tool: None } }
}

fn over(key: String, text: String, anchor: Rect) -> Option<Over<String>> {
    (!text.is_empty()).then_some(Over { key, text, anchor })
}

impl Shell {
    /// Every event goes past here first: the pointer's tip waits or moves, a press, a key, the
    /// wheel or the pointer leaving takes it away.
    pub(super) fn tip_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) {
        let was = self.tips.model.shown().map(|o| o.key.clone());
        let now = Instant::now();
        match event {
            Event::PointerMove { x, y } => {
                let o = self.tip_at(cx, *x, *y);
                // the keyboard's tip stays until the pointer is over another control
                if o.is_none() && self.tips.focus_key.is_some() { return; }
                self.tips.focus_key = None;
                self.tips.model.hover_at(now, o, (*x, *y));
            }
            Event::Press { x, y, .. } => {
                let k = self.tip_at(cx, *x, *y).map(|o| o.key);
                self.tips.model.press(k);
                self.tips.focus_key = None;
            }
            Event::Key(_) => { self.tips.model.hide(); self.tips.focus_key = None; self.tips.after_key = true; }
            Event::Wheel { .. } | Event::PointerLeave | Event::Text(_) => { self.tips.model.hide(); self.tips.focus_key = None; }
            Event::Focus(false) => { self.tips.model.hide(); self.tips.focus_key = None; }
            _ => {}
        }
        if was != self.tips.model.shown().map(|o| o.key.clone()) { cx.request_redraw_all(); }
    }

    /// After a key: the control the keyboard is on shows its tip after the delay, as the pointer's
    /// would (only while the focus ring shows: the keyboard was used last).
    pub(super) fn tip_for_focus(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(id) = self.focus.focused().filter(|id| self.focus.ring_visible(*id)) else { return };
        let Some(text) = self.focus_tip(id) else { return };
        let Some(r) = self.focus_rect(cx, id) else { return };
        let key = format!("{}focus:{id:?}", if matches!(id, Fid::Rail(_)) || (matches!(id, Fid::Compose | Fid::Fold) && self.folded()) { BESIDE } else { "" });
        self.tips.focus_key = Some(key.clone());
        self.tips.model.hover(Instant::now(), over(key, text, r));
    }

    /// The tip of a keyboard stop that shows only an icon.
    fn focus_tip(&self, id: Fid) -> Option<String> {
        Some(match id {
            Fid::Rail(i) => tip::rail(i, self.accounts.get(self.active).map(|a| a.unread).unwrap_or(0)),
            Fid::AssistantDrawer => tip::assistant(),
            Fid::Compose if self.folded() => tip::keyed("New message", Cmd::Compose),
            Fid::Fold => (if self.folded() { "Show the folders" } else { "Hide the folders" }).to_string(),
            Fid::Comp(p) => self.comp_tip(p)?,
            Fid::ListHead(p) => self.head_tip(p)?,
            Fid::ReaderTool(t) => self.reader_tool_tip(t),
            Fid::PageTools => self.page_tool()?.1,
            _ => return None,
        })
    }

    /// A reader toolbar button's tip, read from the state a press acts on (`reader_tool_state`):
    /// Unstar on a starred message, Mark as read on an unread one, Not spam in Spam.
    fn reader_tool_tip(&self, t: rp::Tool) -> String {
        let (starred, unread, junk) = self.reader_tool_state();
        let group = matches!(self.reader_scope(), Some(super::reading::ReaderScope::Group { .. }));
        tip::reader_tool_in(t, starred, junk, unread, group)
    }

    // ---------------- the pages' icon buttons from the keyboard ----------------

    /// The icon-only buttons of the page on screen (Calendar, Contacts, Files), in reading order:
    /// what the page-tools stop walks.
    pub(super) fn page_tools(&self) -> Vec<(String, String, Rect)> {
        if self.signed_out() { return vec![]; }
        match self.view {
            RailItem::Calendar if self.cal_on() => self.cal.page.as_ref().map(|p| p.tip_targets()).unwrap_or_default(),
            RailItem::Contacts => self.contacts.page.as_ref().map(|p| p.tip_targets()).unwrap_or_default(),
            RailItem::Files => self.files.page.as_ref().map(|p| p.tip_targets()).unwrap_or_default(),
            _ => vec![],
        }
    }

    /// The page on screen has a popup, a question or an editor of its own open (it has the keys).
    pub(super) fn page_popup(&self) -> bool {
        match self.view {
            RailItem::Calendar => self.cal.page.as_ref().is_some_and(|p| p.popup_open()),
            RailItem::Contacts => self.contacts.page.as_ref().is_some_and(|p| p.popup_open()),
            RailItem::Files => self.files.page.as_ref().is_some_and(|p| p.popup_open()),
            _ => false,
        }
    }

    /// The button the page-tools stop is on: (key, tip, place).
    pub(super) fn page_tool(&self) -> Option<(String, String, Rect)> {
        let v = self.page_tools();
        let n = v.len();
        (n > 0).then(|| v[self.tips.tool_at.min(n - 1)].clone())
    }

    pub(super) fn restore_page_tool(&mut self) {
        let Some(key) = self.tips.restore_tool.take() else { return };
        if !self.focus.is_focused(Fid::PageTools) { return; }
        let tools = self.page_tools();
        if let Some(at) = tools.iter().position(|t| t.0 == key)
            .or_else(|| tools.iter().position(|t| t.1 == "More actions"))
        {
            self.tips.tool_at = at;
        }
    }

    /// A key while the page-tools stop has the keyboard: the arrows, Home and End move between
    /// the buttons, Enter or Space presses the one it is on (as a click would). True when taken.
    pub(super) fn page_tools_key(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.focus.focused() != Some(Fid::PageTools) || self.modal_open() || self.menu.is_some() || self.page_popup() { return false; }
        let Event::Key(k) = event else { return false };
        let Some(name) = &k.name else { return false };
        let n = self.page_tools().len();
        if n == 0 { return false; }
        let at = self.tips.tool_at.min(n - 1);
        match name {
            KeyName::Left | KeyName::Up => self.tips.tool_at = at.saturating_sub(1),
            KeyName::Right | KeyName::Down => self.tips.tool_at = (at + 1).min(n - 1),
            KeyName::Home => self.tips.tool_at = 0,
            KeyName::End => self.tips.tool_at = n - 1,
            KeyName::Enter | KeyName::Space => {
                let Some((_, _, r)) = self.page_tool() else { return false };
                let (x, y) = (r.cx(), r.cy());
                self.event(cx, Event::PointerMove { x, y });
                self.event(cx, Event::Press { x, y, button: Button::Left, clicks: 1 });
                self.event(cx, Event::Release { x, y, button: Button::Left });
                // the keyboard stays on the buttons; a popup of the page's own that the press opened
                // takes it (the page hears keys only while it has the focus), as a window menu does
                if self.page_popup() {
                    let page = match self.view { RailItem::Calendar => Fid::Calendar, RailItem::Contacts => Fid::Contacts, _ => Fid::Files };
                    self.focus.focus(page);
                } else if !self.modal_open() { self.focus.focus(Fid::PageTools); }
                self.focus.key_used();
            }
            _ => return false,
        }
        self.focus.key_used();
        cx.request_redraw_all();
        true
    }

    /// The timer fired: the waiting tip shows if its time has come.
    pub(super) fn tip_tick(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.tips.model.tick(Instant::now()) { cx.request_redraw_all(); }
    }

    /// Asks the host for a wake when the waiting tip is due (after every event).
    pub(super) fn tip_timer(&mut self, cx: &mut Cx<'_, Msg>) {
        match self.tips.model.deadline() {
            Some(at) => { self.timers.arm_in(Timer::Tip, cx.now(), at.saturating_duration_since(Instant::now())); }
            None => { self.timers.cancel(Timer::Tip); }
        }
    }

    /// A popup or a dialog opened: no tip stays over it.
    pub(super) fn tip_hide(&mut self) { self.tips.model.hide(); self.tips.focus_key = None; }

    /// The control with a tip under the pointer at `x, y`, if any.
    pub(super) fn tip_at(&self, cx: &Cx<'_, Msg>, x: f32, y: f32) -> Option<Over<String>> {
        if self.signed_out() || self.menu.is_some() || self.modal_open() || self.fm.drag.is_dragging() || self.popups().over(x, y) { return None; }
        if let Some(tip) = self.ai_tip(x, y) { return Some(tip); }
        let (w, _) = cx.size();
        let f = self.frame(cx);
        for (n, b) in [(0, WinButton::Close), (1, WinButton::Max), (2, WinButton::Min)] {
            let r = layout::caption(w, n);
            if r.contains(x, y) { return over(format!("cap:{n}"), tip::caption(b, cx.maximized()), r); }
        }
        if let Some(c) = f.search.and_then(|r| self.search.clear_rect(r)).filter(|c| c.contains(x, y)) {
            return over("search-clear".into(), "Clear the search".into(), c);
        }
        if f.rail.contains(x, y) {
            let unread = self.accounts.get(self.active).map(|a| a.unread).unwrap_or(0);
            return self.rail_items(f.rail).into_iter().find(|(_, r)| r.contains(x, y))
                .and_then(|(i, r)| {
                    let text = if i == RailItem::Mail && self.compact_composer(f.title.w) {
                        "Open the mail folder list".into()
                    } else { tip::rail(i, unread) };
                    over(format!("{BESIDE}rail:{i:?}"), text, r)
                });
        }
        if let Some(Target::ToastClose(k)) = self.toast_at(x, y) {
            return self.toasts_close_rect(k).and_then(|r| over(format!("toast:{k}"), "Dismiss".into(), r));
        }
        if let Some(d) = self.dock_tip_at(x, y) { return Some(d); }
        if self.view == RailItem::Settings {
            if let Some(tip) = self.settings_page.as_ref().and_then(|p| p.window_tip(x, y)) { return Some(tip); }
        }
        match self.view {
            RailItem::Calendar => {
                if let Some(page) = self.cal.page.as_ref().filter(|_| self.cal_on()) {
                    if let Some((k, t, r)) = page.tip_at(x, y) { return over(format!("cal:{k}"), t, r); }
                }
            }
            RailItem::Contacts => {
                if let Some(page) = self.contacts.page.as_ref() {
                    if let Some((k, t, r)) = page.tip_at(x, y) { return over(format!("ct:{k}"), t, r); }
                }
            }
            RailItem::Files => {
                if let Some(page) = self.files.page.as_ref() {
                    if let Some((k, t, r)) = page.tip_at(x, y) { return over(format!("fl:{k}"), t, r); }
                }
            }
            RailItem::Mail => {
                // the Attach from Files picker over the composer
                if let Some(page) = self.files.picker.as_ref().filter(|_| self.composer_in_main()) {
                    if let Some((k, t, r)) = page.tip_at(x, y) { return over(format!("pick:{k}"), t, r); }
                }
            }
            _ => {}
        }
        // the composer hit-tests its own parts (its events come before the shell's)
        if self.view == RailItem::Mail && self.files.picker.is_none() && self.composer_in_main() {
            if let Some(k) = self.composer.as_ref() {
                if let Some(p) = k.part_at(x, y) {
                    let r = k.rect(p)?;
                    return over(format!("comp:{p:?}"), self.comp_tip(p)?, r);
                }
            }
        }
        // the shell's own parts (the mail view's, and the sidebar's in every view)
        match self.target(cx, x, y)? {
            Target::AssistantDrawer => over("reader:assistant".into(), tip::assistant(), self.focus_rect(cx, Fid::AssistantDrawer)?),
            Target::Tool(t) => {
                let r = self.reader.tool_rect(t)?;
                over(format!("tool:{t:?}"), self.reader_tool_tip(t), r)
            }
            Target::Part(part @ rp::Part::Banner(i, _)) if self.reader.banners.get(i as usize)?.key == "replied" => {
                over("replied".into(), "Open your reply (Alt+R)".into(), self.reader.part_rect(part)?)
            }
            Target::Part(part @ rp::Part::Lighting(card)) => {
                let flip = match card {
                    Some(i) => self.reader.flipped_cards.contains(&self.reader.conv.as_ref()?.cards.get(i as usize)?.id),
                    None => self.reader.flip_light,
                };
                let mode = if settings::bool_pref("emailAlwaysLightMode", false) == flip { "light" } else { "dark" };
                over(format!("lighting-{card:?}-{mode}"), format!("Show this message in {mode} mode (Alt+L)"), self.reader.part_rect(part)?)
            }
            Target::Part(rp::Part::Unsub) => {
                let r = self.reader.part_rect(rp::Part::Unsub)?;
                over("unsub".into(), self.reader.unsub_tip.clone()?, r)
            }
            Target::Part(rp::Part::VerifiedBrand) => {
                let r = self.reader.part_rect(rp::Part::VerifiedBrand)?;
                over("verified-brand".into(), self.reader.brand_tip.clone()?, r)
            }
            Target::Part(rp::Part::CardVerifiedBrand(i)) => {
                let r = self.reader.part_rect(rp::Part::CardVerifiedBrand(i))?;
                over(format!("verified-brand:{i}"), self.reader.card_brand_tips.get(&i)?.clone(), r)
            }
            Target::Part(p @ (rp::Part::Att(_) | rp::Part::CardAtt(_, _))) => {
                over(format!("attachment:{p:?}"), self.reader.attachment_tip(p)?.into(), self.reader.part_rect(p)?)
            }
            Target::ListHead(p) => over(format!("head:{p:?}"), self.head_tip(p)?, self.head_rect(p)?),
            Target::RowControl(i, action) => {
                let row = self.mlist.rows.get(i)?;
                let box_rect = self.mlist.row_rect(self.list_body(&f), i)?;
                let rect = mlist::RowControls::load().rect_of(box_rect, &self.m, row, action)?;
                let label = if action == mlist::RowAction::Archive && self.mail_action_folder() == mail::SEARCH {
                    self.archive_slot(std::slice::from_ref(&row.id), self.mail_action_folder(), true)
                        .map_or("Archive", |(_, label)| label).to_string()
                } else { action.tip(row) };
                over(format!("row:{i}:{action:?}"), label, rect)
            }
            Target::Comp(p) => {
                let r = self.composer.as_ref()?.rect(p)?;
                over(format!("comp:{p:?}"), self.comp_tip(p)?, r)
            }
            Target::Compose if self.folded() => {
                let r = layout::strip_parts(f.side, &self.m).compose;
                over(format!("{BESIDE}compose"), tip::keyed("New message", Cmd::Compose), r)
            }
            Target::Fold => {
                let r = if self.folded() { layout::strip_parts(f.side, &self.m).unfold } else { self.side_parts(f.side).fold };
                let key = if self.folded() { format!("{BESIDE}fold") } else { "fold".into() };
                over(key, (if self.folded() { "Show the folders" } else { "Hide the folders" }).into(), r)
            }
            Target::TreeRow(i) => {
                let row = self.tree.outline.visible().get(i)?;
                let text = match &row.id {
                    Key::Account => "Switch account".to_string(),
                    Key::Section(crate::ui::folder_tree::Section::AcrossAccounts) => "Show or hide the combined views".to_string(),
                    _ => unified_folder_tip(&row.id)?,
                };
                let rect = self.target_rect(cx, Target::TreeRow(i))?;
                over(format!("{BESIDE}tree:{i}"), text, rect)
            }
            Target::Strip(i) => {
                let k = self.tree.strip().get(i).cloned()?;
                let items = layout::strip_parts(f.side, &self.m).items;
                let r = rp::clip_to_view(self.strip_rect(items, i)?, items)?;
                let n = self.tree.unread(&k);
                let label = unified_folder_tip(&k).unwrap_or_else(|| {
                    let base = self.tree.label(&k);
                    if self.tree.has_combined() && matches!(k, Key::Folder(_)) {
                        if let Some((_, email)) = self.tree.account() {
                            return format!("{base} in {email}");
                        }
                    }
                    base
                });
                let text = if n > 0 { format!("{label} \u{b7} {n}") } else { label };
                over(format!("{BESIDE}strip:{i}"), text, r)
            }
            _ => None,
        }
    }

    /// A list head part's tip: the folder name's is its count, an icon button's its name.
    pub(super) fn head_tip(&self, part: list_head::HeadPart) -> Option<String> {
        use list_head::{HeadPart, SelAct};
        Some(match part {
            HeadPart::Name => {
                let (total, _) = mail::list_counts();
                let noun = if mail::list_collapsed() { "conversation" } else { "message" };
                let suffix = if total == 1 { "" } else { "s" };
                format!("{} {noun}{suffix}", fmt_count(total))
            }
            HeadPart::Refresh => tip::keyed("Refresh", Cmd::Refresh),
            HeadPart::Check => {
                if self.mlist.selected_count() >= self.mlist.rows.len() { "Clear selection" }
                else if mail::has_more() { "Select all loaded" }
                else { "Select all" }.into()
            }
            HeadPart::Sel(a) => {
                let cmd = match a { SelAct::Archive => Cmd::Archive, SelAct::Delete => Cmd::Delete, SelAct::Read => Cmd::Read, SelAct::Move => Cmd::Move, SelAct::Tag => Cmd::Tag, SelAct::Spam => Cmd::Spam };
                tip::keyed(self.sel_label(a, &self.targets(true)), cmd)
            }
            p => p.tip_label()?.to_string(),
        })
    }

    /// A composer part's tip: its footer's icon buttons and the small buttons in its rows.
    pub(super) fn comp_tip(&self, part: CPartTip) -> Option<String> {
        let k = self.composer.as_ref()?;
        Some(match part {
            CPartTip::Attach => "Attach files".into(),
            CPartTip::FromFiles => "Attach from Files".into(),
            CPartTip::ImagePrev => "Previous inline image".into(),
            CPartTip::ImageNext => "Next inline image".into(),
            CPartTip::BodyImage(_, crate::ui::composer::ImageAction::Remove) => "Remove inline image".into(),
            CPartTip::Templates => "Templates".into(),
            CPartTip::More => "More compose actions".into(),
            CPartTip::FormatMore => "More formatting".into(),
            CPartTip::Status => k.footer_status().into(),
            CPartTip::Proofread => "Proofread spelling".into(),
            CPartTip::Ai => "AI writing help".into(),
            CPartTip::Format(command) if command.hint().is_empty() => command.label().into(),
            CPartTip::Format(command) => format!("{} ({})", command.label(), command.hint()),
            CPartTip::SpellingPrev => "Previous spelling issue".into(),
            CPartTip::SpellingNext => "Next spelling issue".into(),
            CPartTip::Priority => format!("Priority: {} (click to change)", match k.priority_label() { "" => "Normal", l => l }),
            CPartTip::Options => "Options: read receipt, delivery notification".into(),
            CPartTip::FileIn => format!("{}: once sent, your message and the one you're answering go to this folder", k.file_in_label()),
            CPartTip::Discard => "Discard the draft".into(),
            CPartTip::Close => tip::keyed("Close (the draft is kept)", Cmd::CloseComposer),
            CPartTip::Schedule => "Send later".into(),
            CPartTip::Send => tip::keyed("Send", Cmd::Send),
            CPartTip::Quote => k.quote_tip().into(),
            CPartTip::PopOut => "Open this draft in a window of its own".into(),
            CPartTip::AttRemove(i) => format!("Remove {}", crate::compose::attachment_rows().get(i as usize)?.0),
            CPartTip::Chip(f, i) if k.chip_address != Some((f, i as usize)) => k.chips(f).get(i as usize)?.full.clone(),
            CPartTip::ChipX(..) => "Remove".into(),
            CPartTip::FindPrev => "Previous match".into(),
            CPartTip::FindNext => "Next match".into(),
            CPartTip::FindClose => "Close the find bar".into(),
            _ => return None,
        })
    }

    /// Draws the tip that shows, over the content (before the dialogs, menus and popups).
    pub(super) fn draw_tip(&mut self, p: &mut Painter, w: f32, h: f32) -> Option<Rect> {
        self.ov.tooltip = None;
        // Card geometry can change between pointer events, including before a waiting tip fires.
        if let Some(over) = self.tips.model.shown().or_else(|| self.tips.model.waiting())
            .filter(|over| over.key.starts_with(tip::FILTER_TIP))
        {
            if self.view == RailItem::Settings
                && self.settings_page.as_ref().and_then(|page| page.window_tip(self.pointer.0, self.pointer.1)).as_ref() != Some(over)
            {
                self.tip_hide();
                self.timers.cancel(Timer::Tip);
                return None;
            }
        }
        let tip = self.tips.model.shown()?;
        if tip.key.starts_with(tip::FILTER_SUMMARY_TIP) || tip.key.starts_with("comp:Chip(") {
            let bubble = mdshared_ui::overlay::Bubble::tip_wrapped(p, &tip.text, tip.anchor, w, h, 420.0);
            bubble.draw(p, &self.col.pal);
            self.ov.tooltip = Some(bubble.rect());
            return Some(bubble.rect());
        }
        let tip = tip::tip(p, &tip.key, &tip.text, tip.anchor, w, h);
        tip.draw(p, &self.col.pal);
        self.ov.tooltip = Some(tip.rect());
        Some(tip.rect())
    }
}

fn unified_folder_tip(key: &Key) -> Option<String> {
    let Key::Folder(id) = key else { return None };
    let scope = if crate::unified::cross_account() { "across accounts" } else { "in this account" };
    let view = match id.as_str() {
        crate::unified::FOLDER_ID => "All inboxes",
        crate::unified::UNREAD_FOLDER => "Unread mail",
        crate::unified::STARRED_FOLDER => "Combined starred mail",
        crate::shared_mail::ALL_MAIL => "All mail",
        _ => return None,
    };
    Some(format!("{view} {scope}"))
}

/// The composer's parts, as the tips name them.
pub(super) use crate::ui::composer::Part as CPartTip;

#[cfg(test)]
mod tests {
    use super::*;
    use mdshared_ui::{gfx::Gfx, overlay::Bubble};

    #[test]
    fn r3_2_painted_tooltip_blocks_clicks_over_mail() {
        let mut shell = Shell::new(true);
        let mut bitmap = mdshared_text::Bitmap::new(620, 620);
        let mut gfx = Gfx::new();
        let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let now = Instant::now();
        shell.tips.model = Tooltip::new().with_delay(Duration::ZERO);
        shell.tips.model.hover(now, over("mail".into(), "Mail".into(), Rect::new(160.0, 400.0, 20.0, 20.0)));
        shell.tips.model.tick(now);
        let r = shell.draw_tip(&mut p, 620., 620.).unwrap();
        assert_eq!(shell.overlay_pointer(&Event::Press { x: r.cx(), y: r.cy(), button: Button::Left, clicks: 1 }, None), Some(None));
        shell.tip_hide();
        assert!(shell.draw_tip(&mut p, 620., 620.).is_none());
        assert_eq!(shell.overlay_pointer(&Event::Release { x: 330., y: 500., button: Button::Left }, None), Some(None));
    }

    #[test]
    fn review_filter_summary_tip_wraps_the_plain_text() {
        let mut shell = Shell::new(true);
        let mut bitmap = mdshared_text::Bitmap::new(640, 480);
        let mut gfx = Gfx::new();
        let p = &mut Painter::new(&mut bitmap, &mut gfx, 1.0);
        let text = format!("If Subject contains “{}”", "urgent  billing details ".repeat(14));
        let anchor = Rect::new(170.0, 160.0, 220.0, 20.0);
        let now = Instant::now();
        shell.tips.model = Tooltip::new().with_delay(std::time::Duration::ZERO);
        shell.tips.model.hover(now, over("filter-summary-1-If".into(), text.clone(), anchor));
        shell.tips.model.tick(now);
        let expected = Bubble::tip_wrapped(p, &text, anchor, 640.0, 480.0, 420.0).rect();
        assert!(expected.h > 40.0);
        assert_eq!(shell.draw_tip(p, 640.0, 480.0), Some(expected));
    }

    #[test]
    fn review_motion_hides_stored_filter_hover_tip() {
        let mut shell = Shell::new(true);
        let shared = crate::server_settings::Shared::default();
        {
            let mut cache = shared.lock().unwrap();
            cache.demo = true;
            cache.rules = crate::rule_settings::demo_rules();
        }
        let mut page = crate::ui::settings_page::Page::new(false, crate::settings::Account::default());
        page.srv = Some(shared);
        page.server_ready = true;
        assert!(page.open_id(crate::settings::page::FILTERS));
        let mut bitmap = mdshared_text::Bitmap::new(1000, 960);
        let mut gfx = Gfx::new();
        let p = &mut Painter::new(&mut bitmap, &mut gfx, 1.0);
        page.draw_page(p, &shell.col.pal, Rect::new(0.0, 0.0, 1000.0, 960.0), &shell.m, false, &mut mdshared_ui::anim::Animator::new());
        let body = page.body_rect();
        let (x, y, over_grip) = (body.y as i32..body.bottom() as i32).find_map(|y| {
            let x = body.x + 18.0;
            let tip = page.filter_tip(x, y as f32)?;
            tip.text.starts_with("Drag to reorder").then_some((x, y as f32, tip))
        }).expect("fixture's first card grip");
        page.press(x, y, Mods::default(), 1);
        assert!(page.filter_reordering());
        shell.settings_page = Some(page);
        shell.view = RailItem::Settings;
        shell.pointer = (x, y);
        let now = Instant::now();
        shell.tips.model = Tooltip::new().with_delay(std::time::Duration::ZERO);
        shell.tips.model.hover(now, Some(over_grip.clone()));
        shell.tips.model.tick(now);
        assert!(shell.draw_tip(p, 1000.0, 960.0).is_none());
        assert!(shell.tips.model.shown().is_none());
        shell.tips.model = Tooltip::new();
        shell.tips.model.hover(now, Some(over_grip));
        assert!(shell.tips.model.waiting().is_some());
        assert!(shell.draw_tip(p, 1000.0, 960.0).is_none());
        assert!(shell.tips.model.waiting().is_none());
    }
}
