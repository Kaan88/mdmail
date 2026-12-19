//! Route the page families' native scrollbars before the content under their tracks.
use super::*;
use crate::ui::calendar_page::View as CalView;
use crate::ui::kit::scroll::Input;

fn task_panel_bar_blocked(blocked: bool, view: CalView) -> bool {
    blocked || view != CalView::Tasks
}

impl Shell {
    pub(super) fn page_scroll(&mut self, cx: &mut Cx<'_, Msg>, input: Input<'_>) -> bool {
        let modal_blocked = self.signed_out() || self.specimen || self.popups().any() || self.modal_open();
        let blocked = modal_blocked || self.cal_modal()
            || (self.view == RailItem::Files && self.files_bar_blocked()) || self.files_has_preview();
        let obstructed = match input {
            Input::Event(event @ (Event::Press { .. } | Event::PointerMove { .. })) => {
                popup::event_point(event, self.pointer).is_some_and(|(x, y)| {
                    let frame = self.frame(cx);
                    self.side.dragging() || self.list.dragging() || self.reader.selecting
                        || [frame.side_grip, frame.list_grip, frame.assistant_grip].iter().any(|r| r.contains(x, y))
                        || self.toast_rects().any(|r| r.contains(x, y))
                        || (self.view == RailItem::Files && self.files_notice_at(x, y))
                        || (self.fm.transfer.is_some() && self.transfer_card(cx).contains(x, y))
                })
            }
            _ => false,
        };

        if let Some(page) = self.contacts.page.as_mut() {
            if page.scrollbar(cx, input, blocked || self.view != RailItem::Contacts, obstructed) {
                return true;
            }
        }
        if let Some(page) = self.files.page.as_mut() {
            if blocked || self.view != RailItem::Files || page.edit_menu_rect().is_some()
                || (!page.bar.holding() && page.details_cover(self.pointer.0, self.pointer.1)) {
                page.bar.block(cx);
            } else if !obstructed || page.bar.holding() {
                let extent = page.scroll_extent();
                let out = input.handle(cx, &mut page.bar, extent, extent.area);
                if let Some(offset) = out.offset { page.scroll_to(offset); }
                if out.taken {
                    super::redraw_for(cx, page.clear_hover());
                    return true;
                }
            }
        }
        if let Some(page) = self.admin.page.as_mut() {
            if blocked || self.view != RailItem::Admin {
                page.bar.block(cx);
            } else if !obstructed || page.bar.holding() {
                let extent = page.scroll_extent();
                let out = input.handle(cx, &mut page.bar, extent, extent.area);
                if let Some(offset) = out.offset { page.scroll_to(offset); }
                if out.taken {
                    if page.clear_hover() { cx.request_redraw_all(); }
                    return true;
                }
            }
        }
        if let Some(page) = self.cal.page.as_mut() {
            let editor_blocked = modal_blocked || self.view != RailItem::Calendar || page.has_ask() || page.dlg.is_some();
            if let Some(editor) = page.editor.as_mut() {
                if editor.bar_event(cx, input, editor_blocked, obstructed) { return true; }
            }
            let blocked = blocked || self.view != RailItem::Calendar || page.popup_open();
            let panel_blocked = task_panel_bar_blocked(blocked, page.view);
            if let Some(panel) = page.task_panel.as_mut() {
                if panel_blocked {
                    panel.bar.block(cx);
                } else if !obstructed || panel.bar.holding() {
                    let extent = panel.scroll_extent();
                    let out = input.handle(cx, &mut panel.bar, extent, extent.area);
                    if let Some(offset) = out.offset { panel.set_scroll(offset as f32); }
                    if out.taken { return true; }
                }
            }
            if blocked {
                page.bar.block(cx);
            } else if !obstructed || page.bar.holding() {
                let extent = page.scroll_extent();
                let out = input.handle(cx, &mut page.bar, extent, extent.area);
                if let Some(offset) = out.offset {
                    let act = page.scroll_to(offset);
                    self.cal_act(cx, act);
                } else if out.taken && page.clear_hover() {
                    cx.request_redraw_all();
                }
                if out.taken { return true; }
            }
        }
        if blocked || !self.reader_shown() {
            self.reader.bar.block(cx);
        } else if !obstructed || self.reader.bar.holding() {
            let extent = self.reader.scroll_extent();
            let out = input.handle(cx, &mut self.reader.bar, extent, extent.area);
            if let Some(offset) = out.offset {
                self.reader.scroll_to(offset);
                self.engage_reader();
            }
            if out.taken {
                // the bar took the move or press: the window's cursor pass does not run, so the
                // body's text cursor would stay; on the bar the pointer is the arrow
                cx.set_cursor(mdshared_ui::cursor::Cursor::Default);
                if self.hover.take().is_some() { cx.request_redraw_all(); }
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_tasks_view_can_use_the_task_panel_bar() {
        for view in [CalView::Day, CalView::Week, CalView::Month, CalView::Agenda] {
            assert!(task_panel_bar_blocked(false, view));
        }
        assert!(!task_panel_bar_blocked(false, CalView::Tasks));
        assert!(task_panel_bar_blocked(true, CalView::Tasks));
    }
}
