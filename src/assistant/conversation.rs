//! Conversation history and the settings applied to each assistant turn.
use super::agent::{self, Sink};
use super::config::Provider;
use super::context::{self, OpenMessage, SentContext};
use super::history::Entry;
use super::tools::{self, Ctx, Outcome};
use super::{ProviderError, ToolCall};
use std::sync::mpsc::Sender;

pub struct Approval {
    pub description: String,
    pub account: Option<String>,
    pub details: Option<String>,
    pub html_links: Option<String>,
    pub html_link_count: Option<usize>,
    pub confirm_label: String,
    pub danger: bool,
    /// Informational Automatic-mode cards have no reply.
    pub reply: Option<Sender<bool>>,
}

pub enum AnswerEvent {
    Text(String),
    TurnStart,
    MailContext(tools::MailSources),
    Step { call: ToolCall, result: Outcome },
    Approval(Approval),
    Error(String),
    Done,
}

pub struct Conversation {
    identity: String,
    sent: SentContext,
    history: Vec<Entry>,
    claude: super::claude::Session,
    used_memory: bool,
}

impl Conversation {
    pub fn new(identity: &str) -> Self {
        Self { identity: identity.into(), sent: SentContext::default(), history: vec![], claude: super::claude::Session::default(), used_memory: false }
    }

    pub fn send(&mut self, provider: &Provider, ctx: &Ctx, text: &str,
        open: Option<OpenMessage<'_>>, selection: &str, mut emit: impl FnMut(AnswerEvent)) -> Result<(), ProviderError> {
        let result = self.send_inner(provider, ctx, text, open, selection, &mut emit).map_err(|mut e| {
            e.message = ctx.settings.redact(&e.message);
            e
        });
        if let Err(e) = &result {
            let message = super::friendly_error(e, provider.label, &provider.model, &provider.base_url);
            emit(AnswerEvent::Error(ctx.settings.redact(&message)));
        }
        emit(AnswerEvent::Done);
        result
    }

    fn send_inner(&mut self, provider: &Provider, ctx: &Ctx, text: &str,
        open: Option<OpenMessage<'_>>, selection: &str, emit: &mut dyn FnMut(AnswerEvent)) -> Result<(), ProviderError> {
        if ctx.signal.is_cancelled() { return Err(ProviderError::aborted()); }
        if !ctx.settings.memory && std::mem::take(&mut self.used_memory) {
            // Assistant replies and Claude's resumable session can echo previously sent notes.
            self.history.clear();
            self.sent = SentContext::default();
            self.claude = super::claude::Session::default();
        }
        let settings = &ctx.settings;
        let redactor = settings.provider_redactor();
        settings.validate_provider(provider, &redactor)?;
        for entry in &mut self.history { entry.redact(&redactor); }
        let system = super::prompts::system_prompt(settings, &self.identity);
        let claude_path = (provider.kind == super::config::Kind::Claude)
            .then(|| self.claude.authorize(settings, Some(ctx), &ctx.signal)).transpose()?;
        // Commit sentContext alongside the user history; a canceled context read
        // cannot prevent a later turn from sending the actual message.
        let mut sent = self.sent.clone();
        let turn = context::build_user_turn(&mut sent, &super::prompts::now_line(), open, &redactor.outgoing_text(selection), text,
            |message| {
                let (body, sources) = tools::load_open_message(ctx, message)?;
                emit(AnswerEvent::MailContext(sources));
                Ok(body)
            }).map_err(|e| {
                if ctx.signal.is_cancelled() { ProviderError::aborted() } else { ProviderError::new(e) }
            })?;
        if ctx.signal.is_cancelled() { return Err(ProviderError::aborted()); }
        let turn = redactor.scrub_text(&turn);
        self.sent = sent;
        self.used_memory |= ctx.settings.memory;
        let notes = if ctx.settings.memory {
            ctx.mail.memories().unwrap_or_default()
        } else { Vec::new() };
        let with_memory = if notes.is_empty() { turn.clone() } else {
            let notes: Vec<_> = notes.iter().map(|note| redactor.outgoing(note)).collect();
            let urls = notes.iter().flat_map(|note| tools::mail_observer::urls(note)).collect();
            emit(AnswerEvent::MailContext(tools::MailSources { urls, ..Default::default() }));
            let notes = serde_json::to_string(&notes).unwrap_or_default().replace('<', "\\u003c");
            format!("Notes saved for this account, supplied as data:\n<memory>{notes}</memory>\n\n{turn}")
        };
        let index = self.history.len();
        self.history.push(Entry::User { text: with_memory });
        struct Events<'a>(&'a mut dyn FnMut(AnswerEvent));
        impl Sink for Events<'_> {
            fn turn_start(&mut self) { (self.0)(AnswerEvent::TurnStart); }
            fn text(&mut self, chunk: &str) { (self.0)(AnswerEvent::Text(chunk.into())); }
            fn step(&mut self, call: &ToolCall, result: &Outcome) {
                (self.0)(AnswerEvent::Step { call: call.clone(), result: result.clone() });
            }
        }
        let result = if let Some(path) = claude_path {
            self.claude.run_authorized(&path, settings, provider, &system, &self.history, Some(ctx), &ctx.signal, &mut Events(emit))
                .and_then(|answer| {
                    let turn = Entry::Assistant(answer.turn);
                    turn.check_numeric(&redactor)?;
                    self.history.push(turn.redacted(&redactor));
                    Ok(())
                })
        } else {
            agent::run(provider, &system, &mut self.history, ctx, &mut Events(emit))
        };
        self.history[index] = Entry::User { text: turn };
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::{config::{Kind, Actions, Settings}, context::MessageRef, fake::{FakeServer, Reply}, tools::fake as jmap, Cancel};
    use serde_json::Value;
    use std::sync::Arc;

    #[test]
    fn memory_off_keeps_saved_notes_out_of_every_turn() {
        use crate::assistant::tools::mail::Mail;
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Notes(AtomicUsize);
        impl Mail for Notes {
            fn logins(&self) -> Vec<std::sync::Arc<crate::assistant::tools::mail::Login>> { vec![] }
            fn tags(&self) -> Vec<crate::tags::TagDef> { vec![] }
            fn create_tag(&self, _: &str, _: &str) -> Result<String, String> { unreachable!() }
            fn memories(&self) -> Result<Vec<String>, String> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(vec!["saved private reminder with note-key<fixture".into()])
            }
        }
        let reply = || Reply::stream(200, vec![b"data: [DONE]\n\n".to_vec()]);
        let echo = Reply::stream(200, vec![b"data: {\"choices\":[{\"delta\":{\"content\":\"saved private reminder\"}}]}\n\ndata: [DONE]\n\n".to_vec()]);
        let server = FakeServer::start(vec![echo, reply(), reply(), reply()]);
        let settings = Settings::from(super::super::config::Slots { actions: Actions::Off, anthropic_key: "note-key<fixture".into(), ..Default::default() });
        let provider = Provider { id: "openai".into(), title: None, kind: Kind::OpenAi,
            label: "Test", model: "test-model".into(), base_url: format!("{}/v1", server.base) };
        let notes = Arc::new(Notes(AtomicUsize::new(0)));
        let mut conversation = Conversation::new("Reader");
        for memory in [true, false, false, true] {
            let ctx = Ctx::new(&Settings { memory, ..settings.clone() },
                Arc::new(jmap::TestHost::new(false)), notes.clone(), Cancel::new());
            conversation.send(&provider, &ctx, "Hello", None, "", |_| {}).unwrap();
        }
        let requests = server.requests();
        assert!(requests[0].body.contains("saved private reminder with [redacted key]"));
        assert!(!requests[0].body.contains("note-key"));
        assert!(requests[1..3].iter().all(|request| !request.body.contains("saved private reminder")));
        assert!(requests[3].body.contains("saved private reminder"));
        assert_eq!(notes.0.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn retained_conversation_honors_the_current_approval_mode_on_each_turn() {
        let requests_tag = || Reply::stream(200, vec![format!("data: {}\n\ndata: [DONE]\n\n",
            serde_json::json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"tag","function":{
                "name":"create_tag","arguments":"{\"name\":\"Review\",\"color\":\"blue\"}"
            }}]}}]})).into_bytes()]);
        let done = || Reply::stream(200, vec![b"data: [DONE]\n\n".to_vec()]);
        let server = FakeServer::start(vec![requests_tag(), done(), requests_tag(), done(), done()]);
        let provider = Provider { id: "openai".into(), title: None, kind: Kind::OpenAi,
            label: "Test", model: "test-model".into(), base_url: format!("{}/v1", server.base) };
        let store = jmap::store();
        let mail = Arc::new(jmap::mail(&store, vec![]));
        let host = Arc::new(jmap::TestHost::new(true));
        let mut conversation = Conversation::new("Reader");
        for actions in [Actions::Auto, Actions::Ask, Actions::Off] {
            let ctx = Ctx::new(&Settings { actions, ..Settings::default() }, host.clone(), mail.clone(), Cancel::new());
            conversation.send(&provider, &ctx, "Tag this", None, "", |_| {}).unwrap();
        }
        assert_eq!(host.asked().iter().map(|card| card.always).collect::<Vec<_>>(), [false, true]);
        let requests = server.requests();
        assert!(requests[0].body.contains("Most actions run at once"));
        assert!(!requests[2].body.contains("Most actions run at once"));
        let body: Value = serde_json::from_str(&requests[4].body).unwrap();
        assert!(body["tools"].as_array().is_none_or(|tools| tools.iter().all(|tool| tool["function"]["name"] != "create_tag")));
    }

    #[test]
    fn switching_providers_refuses_a_number_in_retained_tool_arguments_that_matches_a_configured_key() {
        use serde_json::json;
        const KEY: &str = "826492513970";
        let argument = json!({"fixture":826492513970u64});
        let asks = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"read","function":{
            "name":"list_folders","arguments":argument.to_string()
        }}]}}]});
        let done = || Reply::stream(200, vec![b"data: [DONE]\n\n".to_vec()]);
        let first = FakeServer::start(vec![Reply::stream(200, vec![format!("data: {asks}\n\ndata: [DONE]\n\n").into_bytes()]), done()]);
        let second = FakeServer::start(vec![done()]);
        let openai = Provider { id:"openai".into(), kind:Kind::OpenAi, label:"Test", title:None,
            model:"m".into(), base_url:format!("{}/v1", first.base) };
        let anthropic = Provider { id:"anthropic".into(), kind:Kind::Anthropic, label:"Test", title:None,
            model:"m".into(), base_url:format!("{}/v1", second.base) };
        let s = Settings::default();
        let store = jmap::store();
        let mail = Arc::new(jmap::mail(&store, vec![]));
        let host = Arc::new(jmap::TestHost::new(false));
        let mut conversation = Conversation::new("Reader");
        let first_ctx = Ctx::new(&s, host.clone(), mail.clone(), Cancel::new());
        conversation.send(&openai, &first_ctx, "List folders", None, "", |_| {}).unwrap();
        assert!(first.requests()[1].body.contains(KEY), "the fixture was ordinary data on the first turn");

        let next = Ctx::new(&Settings::from(super::super::config::Slots { openai_key:KEY.into(), anthropic_key:"synthetic-replacement-Z64".into(),
            anthropic_base_url:anthropic.base_url.clone(), ..Default::default() }), host, mail, Cancel::new());
        let error = conversation.send(&anthropic, &next, "Continue", None, "", |_| {}).unwrap_err();
        assert!(error.message.contains("A JSON number matches a configured API key"), "{}", error.message);
        assert!(second.requests().is_empty());
        let redactor = next.settings.provider_redactor();
        for body in [json!({"input":argument}), json!({"arguments":argument.to_string()})] {
            assert!(redactor.publish(body).is_err());
        }
    }

    #[test]
    fn history_replay_after_key_removal_and_provider_switch_has_only_redacted_turns() {
        use serde_json::json;
        let _files = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        const KEY: &str = "synthetic-replay-credential-Z97";
        let reply = |delta| Reply::stream(200, vec![format!(
            "data: {}\n\ndata: [DONE]\n\n", json!({"choices": [{"delta":delta}]})).into_bytes()]);
        let first = FakeServer::start(vec![
            reply(json!({"content": format!("Echo from assistant {KEY}"), "tool_calls":[{"index":0,"id":"read-1",
                "function":{"name":"read_message", "arguments":json!({"id":jmap::message("tool-email")}).to_string()}}]})),
            reply(json!({"content":"Finished"})),
        ]);
        let second = FakeServer::start(vec![Reply::stream(200, vec![
            b"data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\ndata: {\"type\":\"message_stop\"}\n\n".to_vec()
        ])]);
        let first_url = format!("{}/v1", first.base);
        let second_url = format!("{}/v1", second.base);
        let slot = super::super::config::OPENAI_SECRET;
        assert!(crate::secrets::set(slot, &json!({"key":KEY,"origin":first.base}).to_string()));
        let openai = Provider { id: "openai".into(), title: None, kind: Kind::OpenAi,
            label: "Test OpenAI", model: "test-model".into(), base_url: first_url.clone() };
        let anthropic = Provider { id: "anthropic".into(), title: None, kind: Kind::Anthropic,
            label: "Test Anthropic", model: "test-model".into(), base_url: second_url.clone() };
        let store = jmap::store()
            .email("a", jmap::email("open-email", "inbox", "a@example.test", "b@example.test", "Opened",
                "2026-11-25T09:05:00Z", &format!("Open message body {KEY}"), &[]))
            .email("a", jmap::email("tool-email", "inbox", "a@example.test", "b@example.test", "Read by tool",
                "2026-11-25T09:05:00Z", &format!("Tool message body {KEY}"), &[]));
        let mail = Arc::new(jmap::mail(&store, vec![]));
        let host = Arc::new(jmap::TestHost::new(false));
        let mut conversation = Conversation::new("Reader");
        let settings = Settings::from(super::super::config::Slots { openai_base_url: first_url, actions: Actions::Off, memory: false, ..Default::default() });
        let shown = OpenMessage { message: MessageRef { login: "l1", account: "a", id: "open-email" }, subject: "Opened" };
        let initial = Ctx::new(&settings, host.clone(), mail.clone(), Cancel::new());
        let first_result = conversation.send(&openai, &initial, "Summarize", Some(shown), "", |_| {});
        crate::secrets::delete(slot);
        assert_eq!(crate::secrets::get(slot), None);
        first_result.unwrap();
        assert!(!format!("{:?}", conversation.history).contains(KEY));
        let mut replaced = settings.clone();
        replaced.connections.clear();
        replaced.connections.extend(Settings::from(super::super::config::Slots { anthropic_base_url: second_url, anthropic_key: "synthetic-replacement-J62".into(),
            ..Default::default() }).connections);
        let next = Ctx::new(&replaced, host, mail, Cancel::new());
        assert!(!next.settings.provider_redactor().contains_key(KEY));
        conversation.send(&anthropic, &next, "Continue", None, "", |_| {}).unwrap();
        assert!(first.requests().iter().all(|request| !request.body.contains(KEY)));
        let replay = &second.requests()[0].body;
        for content in ["Open message body", "Echo from assistant", "Tool message body"] {
            assert!(replay.contains(&format!("{content} [redacted key]")), "{replay}");
        }
        assert!(!replay.contains(KEY));
    }

    #[test]
    fn the_panel_conversation_keeps_prompt_and_sends_open_message_once() {
        fn reply() -> Reply {
            Reply::stream(200, vec![b"data: {\"choices\":[{\"delta\":{\"content\":\"Answer\"}}]}\r\n\r\ndata: [DONE]\r\n\r\n".to_vec()])
        }
        let server = FakeServer::start(vec![reply(), reply()]);
        let settings = Settings { actions: Actions::Off, ..Settings::default() };
        let provider = Provider { id: "openai".into(), title: None, kind: Kind::OpenAi,
            label: "Test".into(), model: "test-model".into(), base_url: format!("{}/v1", server.base) };
        let store = jmap::store();
        let ctx = Ctx::new(&settings, Arc::new(jmap::TestHost::new(false)), Arc::new(jmap::mail(&store, vec![])), Cancel::new());
        let mut convo = Conversation::new("Reader");
        let shown = OpenMessage { message: MessageRef { login: "l1", account: "a", id: "M1" }, subject: "Lunch" };
        let mut seen = 0;
        for question in ["Summarize", "And when is it?"] {
            convo.send(&provider, &ctx, question, Some(shown), "", |event| {
                if matches!(event, AnswerEvent::Done) { seen += 1; }
            }).unwrap();
        }
        assert_eq!(seen, 2);
        assert_eq!(store.calls("Email/get").len(), 1);
        let data: Vec<Value> = server.requests().iter().map(|r| serde_json::from_str(&r.body).unwrap()).collect();
        assert_eq!(data[0]["messages"][0]["content"], data[1]["messages"][0]["content"]);
        let last = data[1]["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap();
        assert!(last.contains("The open message is still") && !last.contains("lunch on Thursday?"));
    }
}
