//! Demo-only commands used by the private-desktop transcript probes.
use super::*;

impl Shell {
    pub(in crate::ui::window::assistant_panel) fn ai_text_fixture(&mut self, cx: &mut Cx<'_, Msg>, verb: &str, arg: &str) -> String {
        let scroll_anchor = |feed: &mdshared_ui::feed::Feed| {
            let first = feed.visible().start;
            (first, feed.scroll() - feed.top(first))
        };
        match verb {
            "text-review" => {
                match arg {
                    "reader-a" | "reader-b" => {
                        let off = arg == "reader-a";
                        let id = crate::unified::row_id("demo-review", Some(if off { "a" } else { "b" }), "shared-id");
                        let keywords = if off { json!({"$phishing": true}) } else { json!({}) };
                        let message = json!({"id": id, "threadId": arg, "keywords": keywords, "subject": "Review fixture"});
                        let old = std::mem::replace(&mut self.rx.demo_thread, vec![message]);
                        self.open_message_with_policy(cx, &id, false, false);
                        self.rx.demo_thread = old;
                    }
                    "close-reader" => self.close_reader(cx),
                    "reset" => self.ai_click(cx, Hit::Reset),
                    "passage-blocked" => {
                        let Some(row) = self.reader.guard.current().map(str::to_owned) else { return "error reader unavailable".into(); };
                        let mut message = self.rx.msg.as_deref().cloned();
                        if let Some(message) = &mut message { message["keywords"]["$phishing"] = json!(true); }
                        self.ai_passage(cx, row, message, "Highlighted text", prompts::PassageAsk::Ask);
                    }
                    "unverifiable-url" => {
                        self.ai.event(AnswerEvent::MailContext(tools::MailSources {
                            urls: tools::mail_observer::urls("Calendar location https://example.test/policy"),
                            ..Default::default()
                        }));
                    }
                    "cancel-check-web" => {
                        let token = self.ai.view.begin_link_check(cx.now());
                        self.web_event(cx, crate::ui::webview::WebEvent::Input);
                        if self.ai.view.finish_link_check(&token, cx.now()).is_some() { return "error stale link check".into(); }
                    }
                    "check-pointer-noise" => {
                        let token = self.ai.view.begin_link_check(cx.now());
                        self.event(cx, Event::PointerMove { x: 160.0, y: 150.0 });
                        self.event(cx, Event::PointerLeave);
                        self.event(cx, Event::Wheel { dx: 0.0, dy: 1.0, precise: true });
                        self.web_event(cx, crate::ui::webview::WebEvent::Wheel(1.0));
                        if self.ai.view.finish_link_check(&token, cx.now()) != Some(true) { return "error pointer cancelled check".into(); }
                    }
                    "cancel-check-list" => {
                        let token = self.ai.view.begin_link_check(cx.now());
                        self.event(cx, Event::Press { x: 150.0, y: 150.0, button: Button::Left, clicks: 1 });
                        self.event(cx, Event::Release { x: 150.0, y: 150.0, button: Button::Left });
                        if self.ai.view.finish_link_check(&token, cx.now()).is_some() { return "error stale link check".into(); }
                    }
                    "confirm-url" => {
                        let Some(rect) = self.ai.view.rect(Hit::ConfirmLink) else { return "error no URL confirmation".into(); };
                        let (x, y) = (rect.cx(), rect.cy());
                        self.event(cx, Event::Press { x, y, button: Button::Left, clicks: 1 });
                        self.event(cx, Event::Release { x, y, button: Button::Left });
                    }
                    "configure-key" => {
                        self.ai.log.set_redactor(ai::redact::Redactor::new(["preview-key-alpha-2026"]));
                    }
                    "menu-key" => self.event(cx, Event::MenuKey { mods: Mods::default(), repeat: false }),
                    "stale-copy" => {
                        let Some(row) = self.ai_active_row() else { return "error no transcript row".into(); };
                        self.ai_draft_error(row.index, 0, DraftAction::New, "Demo stale layout".into());
                        self.ai.view.rich_rows.retain(|item| item.id == row.id);
                        self.ai.view.active_row = None;
                        self.ai.view.focus = Some(Hit::Transcript);
                        self.ai.view.demo_copy = None;
                        for key in ['a', 'c'] {
                            self.event(cx, Event::Key(KeyPress { name: Some(KeyName::Char(key)),
                                mods: Mods { ctrl: true, ..Mods::default() }, text: None, repeat: false }));
                        }
                        self.event(cx, Event::MenuKey { mods: Mods::default(), repeat: false });
                    }
                    _ => return "error unknown review fixture".into(),
                }
            }
            "text-fixture" => {
                self.ai.new_chat();
                self.ai.open = true;
                self.ai.view.focus_after_draw = true;
                self.ai.view.demo_contrast = arg == "hc";
                self.ai.log.push(Row::User { text: "Show the review notes.".into(), passage: String::new() });
                self.ai.run = Some(Run::new(None, None));
                let heading = "Review is on **Thursday**. Send notes before the meeting.\n\n[Review agenda](https://example.test/review)\n\n";
                let example = format!("~~~text\n\t{}  \n\n~~~\n\n", "unwrapped code ".repeat(12));
                let rows = (1..=8).map(|i| format!("Paragraph {i}. The review discussion continues here with an example and a reminder for the next meeting.\n\n"))
                    .collect::<String>();
                self.ai.event(AnswerEvent::Text(format!("{heading}{example}{rows}Paused answer.")));
            }
            "text-chunk" if self.ai.run.is_some() => {
                for _ in 0..4 { self.ai.event(AnswerEvent::Text("\n\nAnother streamed paragraph remains visible when you jump to the latest answer.".into())); }
            }
            "text-finish" if self.ai.run.is_some() => {
                self.ai.event(AnswerEvent::Done);
                self.ai.run = None;
            }
            "text-approval" => {
                let (event, _) = approval_event("Send the review update", tools::Approve {
                    name: "send_message", account: Some("robin@example.com".into()), report_after: false, html_links: None, html_link_count: None,
                    details: Some("To: review@example.test\n\nLiteral review **payload**.".into()),
                    confirm_label: Some("Send email".into()), always: true, danger: false,
                });
                self.ai.event(event);
            }
            "text-state" => {
                let selected = self.ai_active_row().and_then(|row| {
                    let entry = &self.ai.log.rows[row.index];
                    let geometry = transcript::RowFlow::new(entry.page.as_ref()?.shown(), row.rect.x + 12.0, row.rect.y);
                    Some(entry.rich.as_ref()?.selected_text(&geometry.flow(row.scale)))
                }).unwrap_or_default();
                let (index, offset) = scroll_anchor(&self.ai.log.feed);
                let mut tree = mdshared_ui::a11y::Tree::new(mdshared_ui::a11y::id("assistant.demo"));
                let rect = self.frame(cx).assistant;
                let (region, focused) = self.ai.accessibility_tree(rect, cx.scale(), self.ai_has_keyboard(), false, &mut tree);
                tree.add(tree.root(), mdshared_ui::a11y::window("Demo", cx.scale(), vec![region]));
                let nodes = tree.end(focused.unwrap_or(region)).nodes;
                let names = nodes.iter().filter_map(|(_, node)| node.label().filter(|label| !label.is_empty()).map(str::to_owned)).collect::<Vec<_>>();
                return json!({
                    "focus": format!("{:?}", self.ai.view.focus), "copy": self.ai.view.demo_copy,
                    "selected": selected, "stuck": self.ai.log.feed.is_stuck(),
                    "off_bottom": self.ai.log.feed.max_scroll() - self.ai.log.feed.scroll(),
                    "anchor_held": self.ai.view.demo_anchor.is_some_and(|(row, old)| row == index && (old - offset).abs() <= 0.5),
                    "approval": self.ai.log.pending.is_some(), "link": self.rx.links.last(), "names": names,
                    "link_count": self.rx.links.len(),
                    "confirm_url": self.ai.view.link_confirmation.as_ref().map(|(_, _, url)| url),
                    "status": self.status,
                    "sources": self.ai.log.sources.members.len(),
                    "a11y_masked": nodes.iter().any(|(_, node)| node.value().is_some_and(|value| value.contains("[redacted key]"))),
                    "a11y_key": nodes.iter().any(|(_, node)| [node.label(), node.value()].into_iter().flatten()
                        .any(|value| self.ai.log.redactor.contains_key(value))),
                    "code_scrolled": self.ai.log.rows.iter().any(|entry| entry.page.as_ref().zip(entry.rich.as_ref())
                        .is_some_and(|(page, view)| page.shown().iter().any(|item| {
                            matches!(item.shape, render::Shape::Scroll { key: Some(key), .. } if view.offset(key) > 0.0)
                        }))),
                }).to_string();
            }
            "text-probe" => {
                if arg == "access-link-last" {
                    use mdshared_ui::a11y::{self, accesskit::{Action, ActionRequest, TreeId}};
                    let Some(&(hit, _)) = self.ai.view.links.last() else { return "error no accessible link".into(); };
                    let mut tree = a11y::Tree::new(a11y::id("assistant.probe"));
                    let panel = self.frame(cx).assistant;
                    let (region, focus) = self.ai.accessibility_tree(panel, cx.scale(), true, false, &mut tree);
                    tree.add(tree.root(), a11y::window("Demo", cx.scale(), vec![region]));
                    let update = tree.end(focus.unwrap_or(region));
                    let Some((&node, _)) = self.ai.view.accessible.iter().find(|(_, (candidate, _))| *candidate == hit)
                        else { return "error missing accessible link".into(); };
                    if !tree.accepts(node) || !update.nodes.iter().any(|(id, n)| *id == node && n.supports_action(Action::Click)) {
                        return "error accessible link cannot be clicked".into();
                    }
                    let request = ActionRequest { action: Action::Click, target_tree: TreeId::ROOT, target_node: node, data: None };
                    self.ai.input = None;
                    self.ai_route_access_action(cx, &request);
                    return "ok".into();
                }
                if arg == "mark" { self.ai.view.demo_anchor = Some(scroll_anchor(&self.ai.log.feed)); return "ok".into(); }
                if arg == "clear-copy" { self.ai.view.demo_copy = None; return "ok".into(); }
                let body = self.ai.view.body;
                let prepare = || -> Option<(f32, f32, f32, f32)> {
                    match arg {
                        "wheel" => Some((body.x + 22.0, body.cy(), 0.0, 10.0)),
                        "thumb" => {
                            let bar = self.ai.view.bars.iter().find(|bar| bar.id == ScrollId::Log)?;
                            Some((bar.thumb.x + bar.thumb.w / 2.0, bar.thumb.cy(), bar.thumb.x + bar.thumb.w / 2.0, bar.thumb.cy() - 10.0))
                        }
                        "copy-answer" => {
                            let (_, r) = self.ai.view.hit_rects.iter().find(|(hit, _)| matches!(hit, Hit::Copy(_)))?;
                            Some((r.x + r.w / 2.0, r.cy(), r.x + r.w / 2.0, r.cy()))
                        }
                        "link" | "link-last" => {
                            let (hit, _) = if arg == "link" { self.ai.view.links.first()? } else { self.ai.view.links.last()? };
                            let Hit::Link(i, piece, id) = *hit else { return None; };
                            let row = self.ai_rich_row(self.ai.log.rows[i].id)?;
                            let entry = &self.ai.log.rows[i];
                            let flow = transcript::RowFlow::new(entry.page.as_ref()?.shown(), row.rect.x + 12.0, row.rect.y);
                            let target = entry.rich.as_ref()?.targets(&flow.flow(row.scale)).into_iter()
                                .find(|at| at.target == (rich::Target::Link { piece, id }))?;
                            let r = *target.rects.first()?;
                            Some((r.x + r.w / 2.0, r.cy(), r.x + r.w / 2.0, r.cy()))
                        }
                        "select" | "code" => {
                            let row = self.ai.view.rich_rows.iter().find(|row| row.index == 1)?;
                            let page = self.ai.log.rows[1].page.as_ref()?;
                            let item = page.shown().iter().find(|item| match arg {
                                "select" => matches!(&item.shape, render::Shape::Text(t) if t.key.is_some()),
                                _ => matches!(&item.shape, render::Shape::Scroll { key: Some(_), .. }),
                            })?;
                            let r = translated(item.rect, row.rect.x + 12.0, row.rect.y);
                            if arg == "select" { Some((r.x + 1.0, r.y + 7.0, r.x + 115.0, r.y + 7.0)) }
                            else { Some((r.x + 12.0, r.bottom() - 6.0, r.x + 70.0, r.bottom() - 6.0)) }
                        }
                        _ => None,
                    }
                };
                let Some((x, y, end_x, end_y)) = prepare() else { return format!("error unavailable probe {arg}"); };
                self.event(cx, Event::PointerMove { x, y });
                if arg == "wheel" {
                    self.event(cx, Event::Wheel { dx: end_x, dy: end_y, precise: true });
                } else {
                    self.event(cx, Event::Press { x, y, button: Button::Left, clicks: 1 });
                    self.event(cx, Event::PointerMove { x: end_x, y: end_y });
                    self.event(cx, Event::Release { x: end_x, y: end_y, button: Button::Left });
                }
            }
            _ => return format!("error unavailable fixture {verb}"),
        }
        cx.request_redraw_all();
        "ok".into()
    }
}
