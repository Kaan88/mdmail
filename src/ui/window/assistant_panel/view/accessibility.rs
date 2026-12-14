//! AccessKit nodes and action routing for the assistant panel.
use super::*;
use mdshared_ui::a11y::accesskit::{Node, NodeId};
use std::rc::Rc;

pub(super) struct Stamp {
    revision: u64,
    announcement: u64,
    focus: Option<Hit>,
    disabled: bool,
    location: (Rect, Rect, f32, f64),
    controls: Vec<(Hit, Rect)>,
    prompt: String,
}

pub(super) struct Nodes {
    entries: Vec<(NodeId, Node)>,
    text_entries: Vec<(NodeId, Rc<Node>, Rect)>,
    region: NodeId,
    focus: Option<NodeId>,
}

impl Nodes {
    fn add_to(&self, tree: &mut mdshared_ui::a11y::Tree, #[cfg(test)] clones: &mut usize) -> (NodeId, Option<NodeId>) {
        for (id, node) in &self.entries { tree.add(*id, node.clone()); }
        for (id, template, rect) in &self.text_entries {
            // Tree::end requires every reachable child in every frame. Keep the shared
            // template until this boundary so the value is only copied once per frame.
            let mut node = template.as_ref().clone();
            #[cfg(test)]
            { *clones += usize::from(node.value().is_some()); }
            node.set_bounds(mdshared_ui::a11y::bounds(*rect));
            tree.add(*id, node);
        }
        (self.region, self.focus)
    }
}

fn approval_node(label: &str, author: &str, rect: Rect) -> mdshared_ui::a11y::accesskit::Node {
    use mdshared_ui::a11y::{self, accesskit::Action};
    let mut node = a11y::button(label, author, rect, false);
    node.remove_action(Action::Click);
    node
}

impl Panel {
    pub(super) fn accessible_focus_allowed(&self, hit: Hit) -> bool {
        let guarded = card_action(hit) || matches!(hit, Hit::Link(..) | Hit::Reset | Hit::Close | Hit::Send | Hit::ConfirmClose | Hit::Actions | Hit::Settings | Hit::ClearSelection | Hit::Stop | Hit::ConfirmLink | Hit::CancelLink);
        !guarded || self.prompt.text().is_empty() && self.prompt.preedit().is_none()
    }

    pub(super) fn accessible_set_prompt(&mut self, value: &str) {
        if self.run.is_none() && self.prompt.preedit().is_none() {
            self.prompt.set_text(value);
        }
    }

    pub(super) fn accessible_move_focus(&mut self, hit: Hit) -> bool {
        if !self.accessible_focus_allowed(hit) { return false; }
        if let Some(row) = hit.feed_row() {
            let next = self.log.feed.rect(self.view.body, row);
            if intersection(self.view.body, next).h == 0.0 {
                self.log.scroll_for_focus(|feed| { feed.reveal(row); });
            }
        }
        self.view.focus = Some(hit);
        if matches!(hit, Hit::Link(..) | Hit::Reset | Hit::Close | Hit::Send | Hit::ConfirmClose | Hit::Actions | Hit::Settings | Hit::ClearSelection | Hit::Stop | Hit::ConfirmLink | Hit::CancelLink) {
            self.view.accessible_card_focus = Some(hit);
        }
        true
    }

    pub(super) fn accessibility_dirty(&mut self, panel: Option<Rect>, scale: f32, focused: bool, disabled: bool) -> bool {
        let view = &mut self.view;
        let Some(panel) = panel else {
            view.a11y_nodes = None;
            return view.a11y_stamp.take().is_some();
        };
        let revision = self.log.accessibility_revision;
        let announcement = self.announcement_id;
        let focus = view.focus.filter(|_| focused);
        let location = (panel, view.body, scale, self.log.feed.scroll());
        let prompt = self.prompt.text();
        if view.a11y_stamp.as_ref().is_some_and(|old| old.revision == revision && old.announcement == announcement
            && old.focus == focus && old.disabled == disabled && old.location == location
            && old.controls == view.hit_rects && old.prompt == prompt)
        {
            return false;
        }
        view.a11y_stamp = Some(Stamp { revision, announcement, focus, disabled, location,
            controls: view.hit_rects.clone(), prompt: prompt.into() });
        view.a11y_nodes = None;
        true
    }

    pub(super) fn accessible_card_focus(&mut self, hit: Hit, invoke: bool) -> bool {
        if !card_action(hit) || !self.accessible_focus_allowed(hit) { return false; }
        let approval = matches!(hit, Hit::Approve(_) | Hit::Skip(_));
        let Some(row) = hit.feed_row() else { return false; };
        let Some(entry) = self.log.rows.get(row) else { return false; };
        if approval && !matches!(&entry.row, Row::Approval { card, .. } if card.reply.is_some()) { return false; }
        self.view.pressed = None;
        self.view.card_painted.remove(&hit);
        self.view.card_samples.retain(|(control, ..)| *control != hit);
        self.view.focus = Some(hit);
        self.view.accessible_card_focus = Some(hit);
        let control = entry.page.as_ref().and_then(|page| page.shown().iter().find(|item|
            matches!(item.shape, render::Shape::Control { hit: control, .. } if control == hit)));
        if let Some(control) = control {
            let top = self.log.feed.top(row) + f64::from(control.rect.y);
            let bottom = top + f64::from(control.rect.h);
            let scroll = self.log.feed.scroll();
            let view = f64::from(self.log.feed.view());
            if top < scroll || bottom > scroll + view {
                let target = if top < scroll { top - 4.0 } else { bottom + 4.0 - view };
                self.log.scroll_for_focus(|feed| { feed.scroll_to(target); });
            }
        } else if !self.view.control_visible(hit) {
            if approval { self.log.reveal_approval(row); }
            else { self.log.scroll_for_focus(|feed| { feed.reveal(row); }); }
        }
        if invoke && approval {
            self.announce(if matches!(hit, Hit::Approve(_)) { "Press Enter to approve" } else { "Press Enter to skip" });
        }
        true
    }

    pub(super) fn return_card_typing_to_prompt(&mut self, event: &Event) {
        let Some(hit) = self.view.accessible_card_focus else { return; };
        if self.view.focus != Some(hit) {
            self.view.accessible_card_focus = None;
            return;
        }
        let typing = matches!(event, Event::Text(text) if !text.is_empty())
            || matches!(event, Event::Preedit(Some(_)))
            || matches!(event, Event::Key(key) if !key.mods.ctrl && !key.mods.alt && key.text.as_ref().is_some_and(|text| !text.is_empty())
                && !matches!(key.name, Some(KeyName::Enter | KeyName::Tab)));
        if typing {
            self.view.accessible_card_focus = None;
            self.view.card_painted.remove(&hit);
            self.view.card_samples.retain(|(control, ..)| *control != hit);
            self.view.pressed = None;
            self.view.focus = Some(Hit::Prompt);
        }
    }

    pub(in super::super) fn accessibility_tree(&mut self, panel: Rect, scale: f32, focused: bool, disabled: bool, tree: &mut mdshared_ui::a11y::Tree)
        -> (NodeId, Option<NodeId>) {
        self.accessibility_dirty(Some(panel), scale, focused, disabled);
        if self.view.a11y_nodes.is_none() {
            self.view.a11y_nodes = Some(self.build_accessibility_nodes(panel, focused, disabled));
        }
        self.view.a11y_nodes.as_ref().unwrap().add_to(tree, #[cfg(test)] &mut self.view.a11y_text_clones)
    }

    fn build_accessibility_nodes(&mut self, panel: Rect, focused: bool, disabled: bool) -> Nodes {
        use mdshared_ui::a11y::{self, accesskit::{Action, Role}};
        let view = &mut self.view;
        #[cfg(test)]
        { view.a11y_builds += 1; }
        #[cfg(test)]
        let text_node_builds = &mut view.a11y_text_builds;
        view.accessible.clear();
        let mut entries = Vec::new();
        let mut text_entries = Vec::new();
        let mut actual_focus = None;
        let mut add = |author: &str, node, hit, row| {
            let id = a11y::id(author);
            entries.push((id, node));
            if let Some(hit) = hit {
                view.accessible.insert(id, (hit, row));
                if focused && view.focus == Some(hit) { actual_focus = Some(id); }
            }
            id
        };
        let mut children = Vec::new();
        for (hit, label) in [
            (Hit::Provider, "AI service and model"), (Hit::Effort, "Effort"),
            (Hit::Reset, "New chat"), (Hit::Settings, "Assistant settings"), (Hit::Close, "Close assistant"),
            (Hit::ConfirmClose, "Close panel and deny the pending action"),
            (Hit::ConfirmLink, "Open confirmed URL"), (Hit::CancelLink, "Cancel URL confirmation"),
            (Hit::CompactBack, "Back to message"),
        ] {
            let Some(rect) = view.hit_rects.iter().find_map(|(h, r)| (*h == hit).then_some(*r)) else { continue; };
            let author = format!("assistant.{hit:?}");
            children.push(add(&author, a11y::button(label, &author, rect, disabled), Some(hit), None));
        }
        if let Some((_, _, href)) = &view.link_confirmation {
            let author = "assistant.link-confirmation";
            children.push(add(author, a11y::text(href, author, Rect::default()), None, None));
        }
        let mut rows = Vec::new();
        let mut message = 0;
        for (index, entry) in self.log.rows.iter().enumerate() {
            let author = format!("assistant.row.{}", entry.id);
            let rect = self.log.feed.rect(view.body, index);
            let visible = intersection(view.body, rect);
            let mut content = Vec::new();
            let label = match &entry.row {
                Row::User { .. } | Row::Answer { .. } => {
                    message += 1;
                    let (speaker, fallback) = match &entry.row {
                        Row::User { text, .. } => ("You", text.as_str()),
                        _ => ("Assistant", ""),
                    };
                    let semantics = entry.page.as_ref().map(|page| page.semantics(&self.log.redactor));
                    let text = semantics.map_or(fallback, |semantics| semantics.text.as_str());
                    let text_author = format!("{author}.text");
                    let make_node = || {
                        #[cfg(test)]
                        { *text_node_builds.entry(entry.id).or_default() += 1; }
                        Rc::new(a11y::text(text, &text_author, Rect::default()))
                    };
                    let uncached = std::cell::OnceCell::new();
                    let cached = semantics.map_or(&uncached, |row| &row.accessibility_text);
                    let id = a11y::id(&text_author);
                    text_entries.push((id, Rc::clone(cached.get_or_init(make_node)), visible));
                    content.push(id);
                    if let Some(semantics) = semantics {
                        for (piece, id, name) in &semantics.links {
                            let (piece, id) = (*piece, *id);
                            let hit = Hit::Link(index, piece, id);
                            let link_author = format!("{author}.link.{piece}.{id}");
                            let rect = view.hit_rects.iter().find_map(|(h, rect)| (*h == hit).then_some(*rect));
                            let link = a11y::link(name, &link_author, rect.unwrap_or_default(), disabled || rect.is_none());
                            content.push(add(&link_author, link, Some(hit), Some(entry.id)));
                        }
                    }
                    format!("{speaker}, message {message}")
                }
                Row::Approval { card, .. } => {
                    for (suffix, details) in [("payload", card.details.as_deref()), ("urls", card.html_links.as_deref())] {
                        if let Some(details) = details {
                            let key = format!("{author}.{suffix}");
                            content.push(add(&key, a11y::text(details, &key, visible), None, None));
                        }
                    }
                    if card.reply.is_some() {
                        if card.html_links.is_some() && entry.page.is_none() {
                            let hit = Hit::HtmlLinks(index);
                            if let Some(rect) = view.hit_rects.iter().find_map(|(h, r)| (*h == hit).then_some(*r)) {
                                let key = format!("{author}.{hit:?}");
                                let mut node = a11y::button("HTML links", &key, rect, disabled);
                                node.remove_action(Action::Click);
                                content.push(add(&key, node, Some(hit), Some(entry.id)));
                            }
                        }
                        let label = if card.confirm_label.is_empty() { "Approve" } else { &card.confirm_label };
                        for (kind, hit, name) in [("approve", Hit::Approve(index), label), ("skip", Hit::Skip(index), "Skip")] {
                            let key = format!("{author}.{kind}");
                            let rect = view.hit_rects.iter().find_map(|(h, r)| (*h == hit).then_some(*r)).unwrap_or(visible);
                            let mut node = approval_node(name, &key, rect);
                            if disabled { node.set_disabled(); }
                            content.push(add(&key, node, Some(hit), Some(entry.id)));
                        }
                    }
                    card.description.clone()
                }
                Row::Error(error) => {
                    let key = format!("{author}.text");
                    let text = self.log.safe_text(&visible_text(error));
                    content.push(add(&key, a11y::text(&text, &key, visible), None, None));
                    "Assistant error".into()
                }
                _ => String::new(),
            };
            if let Some(page) = &entry.page {
                for item in page.shown() {
                    let render::Shape::Control { hit, label, enabled, .. } = &item.shape else { continue; };
                    if matches!(hit, Hit::Approve(_) | Hit::Skip(_)) { continue; }
                    let at = view.hit_rects.iter().find_map(|(h, r)| (h == hit).then_some(*r));
                    let author = format!("{author}.{hit:?}");
                    let mut node = a11y::button(label, &author, at.unwrap_or(visible), disabled || !enabled);
                    if card_action(*hit) { node.remove_action(Action::Click); }
                    content.push(add(&author, node, Some(*hit), Some(entry.id)));
                }
            }
            if !label.is_empty() || !content.is_empty() {
                rows.push(add(&author, a11y::group(&label, &author, visible, content), None, None));
            }
        }
        let mut transcript = a11y::group("Transcript", "assistant.transcript", view.body, rows);
        if !disabled { transcript.add_action(Action::Focus); }
        children.push(add("assistant.transcript", transcript, Some(Hit::Transcript), None));
        if let Some(rect) = view.hit_rects.iter().find_map(|(hit, rect)| (*hit == Hit::ClearSelection).then_some(*rect)) {
            let author = "assistant.ClearSelection";
            children.push(add(author, a11y::button("Clear highlighted passage", author, rect, disabled), Some(Hit::ClearSelection), None));
        }
        if let Some(area) = view.input {
            let prompt = a11y::text_area("Message to assistant", "assistant.prompt", area.rect, self.prompt.text(), disabled);
            children.push(add("assistant.prompt", prompt, Some(Hit::Prompt), None));
        }
        for (hit, name) in [(Hit::Actions, "Actions"), (Hit::Send, "Send"), (Hit::Stop, "Stop"),
            (Hit::OpenAiSettings, "Open AI settings")] {
            let Some(rect) = view.hit_rects.iter().find_map(|(h, r)| (*h == hit).then_some(*r)) else { continue; };
            let author = format!("assistant.{hit:?}");
            children.push(add(&author, a11y::button(name, &author, rect, disabled), Some(hit), None));
        }
        for (id, text) in &self.announcements {
            let author = format!("assistant.announcement.{id}");
            children.push(add(&author, a11y::live_text(text, &author, Rect::default()), None, None));
        }
        let mut node = a11y::group("Assistant conversation", "assistant.panel", panel, children);
        node.set_role(Role::Region);
        let region = add("assistant.panel", node, None, None);
        Nodes { entries, text_entries, region, focus: actual_focus }
    }
}

impl Shell {
    fn ai_accessible_link(&self, request: &mdshared_ui::a11y::accesskit::ActionRequest)
        -> Option<(PresentedRow, rich::Target, String)> {
        use mdshared_ui::a11y::accesskit::Action;
        let &(hit @ Hit::Link(index, piece, id), Some(row_id)) = self.ai.view.accessible.get(&request.target_node)? else { return None; };
        if request.action != Action::Click || !self.ai.view.control_visible(hit) { return None; }
        let row = self.ai_rich_row(row_id).filter(|row| row.index == index)?;
        let target = rich::Target::Link { piece, id };
        let expected = self.ai.view.links.iter().find(|(control, _)| *control == hit)?.1.as_str();
        let href = self.ai_presented_link(index, target, expected)?;
        Some((row, target, href))
    }

    pub(super) fn ai_accessibility_disabled(&self) -> bool {
        self.modal_open() || self.cal_modal() || self.menu.is_some()
            || self.ai.view.menu.is_some() || self.ai_settings_popover_open() || self.ai.prompt.menu_open()
    }

    pub(in crate::ui::window) fn ai_sync_accessibility(&mut self, cx: &mut Cx<'_, Msg>, frame: &Frame) {
        let panel = self.ai_panel_visible(frame).then(|| self.ai_surface(frame)).flatten();
        let focused = self.ai_has_keyboard();
        let disabled = self.ai_accessibility_disabled();
        if self.ai.accessibility_dirty(panel, cx.scale(), focused, disabled) { cx.accessibility_changed(); }
    }

    pub(in crate::ui::window) fn ai_accessibility(&mut self, cx: &Cx<'_, Msg>, tree: &mut mdshared_ui::a11y::Tree)
        -> Option<(mdshared_ui::a11y::accesskit::NodeId, Option<mdshared_ui::a11y::accesskit::NodeId>)>
    {
        let frame = self.frame(cx);
        let surface = self.ai_panel_visible(&frame).then(|| self.ai_surface(&frame)).flatten();
        let Some(surface) = surface else { self.ai.view.accessible.clear(); return None; };
        let disabled = self.ai_accessibility_disabled();
        Some(self.ai.accessibility_tree(surface, cx.scale(), self.ai_has_keyboard(), disabled, tree))
    }

    pub(in crate::ui::window) fn ai_access_action(&mut self, cx: &mut Cx<'_, Msg>, req: &mdshared_ui::a11y::accesskit::ActionRequest) -> bool {
        if !self.ai.view.accessible.contains_key(&req.target_node) { return false; }
        if !self.ai_input_visible(cx) || self.modal_open() || self.cal_modal() || self.menu.is_some()
            || self.ai.view.menu.is_some() || self.ai_settings_popover_open() || self.ai.prompt.menu_open()
            || !cx.accessibility_accepts(req.target_node)
        {
            return true;
        }
        self.ai_route_access_action(cx, req)
    }

    pub(super) fn ai_route_access_action(&mut self, cx: &mut Cx<'_, Msg>, req: &mdshared_ui::a11y::accesskit::ActionRequest) -> bool {
        use mdshared_ui::a11y::accesskit::{Action, ActionData};
        let Some(&(hit, row_id)) = self.ai.view.accessible.get(&req.target_node) else { return false; };
        if let Some((index, id)) = hit.feed_row().zip(row_id) {
            if self.ai.log.rows.get(index).is_none_or(|entry| entry.id != id) { return true; }
        }
        if card_action(hit) && matches!(req.action, Action::Click | Action::Focus) {
            if self.ai.accessible_card_focus(hit, req.action == Action::Click) {
                self.ai_focus_pane(cx);
                self.ai.view.focus = Some(hit);
                self.ai.view.reveal_pending = false;
                self.focus.key_used();
                self.ai_redraw(cx);
            }
            return true;
        }
        match req.action {
            Action::Focus if self.ai.accessible_move_focus(hit) => {
                self.ai_focus_pane(cx);
                self.focus.key_used();
                self.ai.view.focus = Some(hit);
                if hit == Hit::Transcript { self.ai_enter_transcript(); }
            }
            Action::Click if matches!(hit, Hit::Link(..)) => {
                if let Some((row, target, href)) = self.ai_accessible_link(req) {
                    self.ai_activate_link(cx, row, target, &href, Some(req.target_node));
                }
            }
            Action::Click if hit == Hit::ConfirmLink && self.ai.view.control_visible(hit) => {
                self.ai_confirm_link(cx, Some(req.target_node));
            }
            Action::Click if !card_action(hit) && self.ai.view.control_visible(hit) => {
                self.ai_click(cx, hit);
            }
            Action::SetValue if hit == Hit::Prompt => {
                if let Some(ActionData::Value(value)) = &req.data { self.ai.accessible_set_prompt(value); }
            }
            _ => {}
        }
        self.ai_redraw(cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdshared_ui::a11y::{self, accesskit::{Action, ActionRequest, TreeId}};

    #[test]
    fn accessible_click_uses_fresh_keywords_and_keeps_the_flag_on_a_later_clean_read() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tools::fake;
        const HREF: &str = "https://example.test";
        let store = fake::store();
        let reads = Arc::new(AtomicUsize::new(0));
        let observed = reads.clone();
        store.override_call(move |calls| {
            let call = &calls[0];
            if call[0] != "Email/get" || call[1]["properties"] != json!(["keywords"]) { return None; }
            assert_eq!(call[1]["ids"], json!(["M1"]));
            let first = observed.fetch_add(1, Ordering::SeqCst) == 0;
            let keywords = if first { json!({"$phishing":true}) } else { json!({}) };
            Some(Ok(vec![json!([call[0], {"accountId":"a","list":[{"id":"M1","keywords":keywords}]}, call[2]])]))
        });
        let mail = Arc::new(fake::mail(&store, vec![]));
        let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(fake::TestHost::new(false)), mail.clone(), Cancel::new());
        let mut shell = Shell::new(true);
        let call = ai::ToolCall { name: "read_message".into(), id: "read".into(), args: json!({"id":fake::message("M1")}), invalid: false };
        let result = tools::run_tool(&call, &ctx).unwrap();
        shell.ai.event(AnswerEvent::Step { call, result });
        shell.ai.event(AnswerEvent::Text(format!("[Link]({HREF})")));
        let log = &mut shell.ai.log;
        let index = log.streaming.unwrap();
        let entry = &mut log.rows[index];
        let row_id = entry.id;
        let mut bitmap = mdshared_text::Bitmap::new(350, 180);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
        render::measure(&mut painter, mdshared_ui::theme::LIGHT, index, entry,
            &log.layouts, &log.redactor, 320.0, 13.0, false, true, false, None);
        let geometry = transcript::RowFlow::new(entry.page.as_ref().unwrap().shown(), 0.0, 0.0);
        let link = &entry.rich.as_ref().unwrap().targets(&geometry.flow(1.0))[0];
        let rich::Target::Link { piece, id } = link.target else { panic!("link target"); };
        let panel = Rect::new(0.0, 0.0, 350.0, 180.0);
        let hit = Hit::Link(index, piece, id);
        shell.ai.view.body = panel;
        shell.ai.view.hit_rects.push((hit, link.bounds));
        shell.ai.view.links.push((hit, HREF.into()));
        shell.ai.view.rich_rows.push(PresentedRow { id: row_id, index, rect: panel, scale: 1.0 });
        shell.ai.view.record_draw(panel, panel, Instant::now(), vec![], false);
        let mut tree = a11y::Tree::new(a11y::id("test"));
        let (region, _) = shell.ai.accessibility_tree(panel, 1.0, true, false, &mut tree);
        tree.add(tree.root(), a11y::window("Test", 1.0, vec![region]));
        let target_node = a11y::id(&format!("assistant.row.{row_id}.link.{piece}.{id}"));
        let update = tree.end(tree.root());
        assert!(update.nodes.iter().any(|(id, node)| *id == target_node && node.supports_action(Action::Click)));
        assert!(tree.accepts(target_node));
        assert!(shell.ai.input.is_none());
        assert!(!shell.ai.log.sources.blocked());
        let request = ActionRequest { action: Action::Click, target_tree: TreeId::ROOT, target_node, data: None };
        for _ in 0..2 {
            let (_, _, href) = shell.ai_accessible_link(&request).expect("accepted AccessKit link");
            let sources = &mut shell.ai.log.sources;
            let verdict = tools::check_link_sources(mail.clone(), sources.members.iter().cloned().collect(), Cancel::new());
            let off = sources.finish_check(verdict);
            assert_eq!(crate::ui::webview::link_action(&href, off), crate::ui::webview::LinkAct::Refuse);
        }
        assert_eq!(reads.load(Ordering::SeqCst), 2);
    }
}
