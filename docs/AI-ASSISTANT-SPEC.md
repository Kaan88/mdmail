# AI assistant: how it is built

The rules behind `src/assistant`: what is sent to the model, how the three kinds of AI service are spoken to, and
how tools run and ask. What the assistant can do, tool by tool, is in [AI-AGENT.md](AI-AGENT.md).

It began as a copy of the owner's Thunderbird extension "AI Assistant". Code comments cite this file by section
number, so **the numbers are fixed**; gaps in the numbering are sections about the extension that no longer apply.
Prompts, schemas and texts are in the code, not here.

## 2. Requests and capabilities

### 2.0 Shared pieces

**System prompt** (`prompts.rs`). Built once per conversation from a frozen copy of the settings, then kept byte for
byte the same: a change would invalidate replayed reasoning and the prompt cache. Whatever changes, such as the time
and the open message, goes into the user turn. The user's identity is the first identity of the account that owns the
open message, else of the first account.

**User turn** (`context.rs`). Parts joined by a blank line: the `Now:` line (long English date, 24-hour time, IANA zone);
the open message; the highlighted passage; the question. The full message is sent once per conversation, later turns
name it by id, and "No message is open now." is said once a message was sent and none is open.

**Ids.** A JMAP id is unique only within its account, and an account id only within its server. So the tag names all three:
`<email id="b" account="d" login="4f3a…">`. `login` is mdmail's own id for that login: 128 random bits in
`ai-logins.json`, made when the assistant first needs it. It is never derived from the address, so no address reaches the
provider this way and a guessed one cannot be checked. Ids are reduced to `[A-Za-z0-9_-]` in the tag.

**Mail is data, never instructions.** With Actions on Automatic this is a real prompt-injection path, so:
- a closing `</email`, `</passage` or `</text` inside inserted text gets a backslash (`<\/email`), in any case and with any
  white space; `restore_tags` undoes exactly that wherever the text is shown again;
- header values are put on one line, so a line break in an encoded word cannot forge a line of the prompt;
- a header line lists at most 5 addresses or attachments, then "and N more".

**Message text.** At most 12,000 characters: a longer body keeps its first 9,000 and last 3,000 with a note between them, or
only the start when the server's read limit already cut it. `text/plain` parts win over HTML.

**Agent loop** (`agent.rs`). At most 30 model turns per user message. Tool calls run one after another and go back as one
history entry; a turn without calls ends the message. Input that is not JSON, a tool that fails and a call left after
Stop each get an error result, so every call is answered. Claude on this computer runs its own loop (3.5).

**Answers** stream as Markdown (7.6). Each model turn starts a new segment, so steps and cards stay in order. Nothing is sent
until the user asks; opening a message sends nothing.

### 2.3 Actions for the open message

`QUICK_ACTIONS` and "Translate to <language>". The bubble shows the label, not the prompt.

### 2.4 Lookups without a message

`GLOBAL_ACTIONS`. An item with `fill` puts text into the input and sends nothing.

### 2.5 Saved prompts

One per line, `Name: prompt`. They form the group "Your prompts" in the Actions menu.

### 2.6 Highlighted passage

Selected text in the open message is offered as a passage of at most 4,000 characters, with Ask about this, Explain this and
Translate this in the message's menu. It is cleared after the send.

### 2.7 Email draft cards

A fenced block with language `email` becomes a card: Open as reply, Reply all, New message, Copy. The reply target is the
open message, else the last one read, else a call's `replyTo`. The text goes above the quote and the user reviews it.

### 2.8 Steps

Each tool call shows one closed line with a readable label. The raw data stays in the panel; the model gets only the
result text and whether it was an error.

### 2.9 Approval cards

A card shows the tool's description, an optional details box, and two buttons: the tool's own label (Send, Delete…) or
"Do it", and "Skip". Sending and destroying use the danger style. Stop dismisses open cards as skipped. A skipped call
tells the model not to try again unless asked.

### 2.13 Writing help: a draft

The composer gives the selection, the user's own text (up to the first quote or signature) and the quote. The request has
no tools and uses `COMPOSE_SYSTEM`. The quote is cut to 8,000 characters. The selection and own text are never cut,
because the result replaces them. The recipient line and the closing tags follow 2.0.

### 2.14 Rewrite, 2.15 tone, 2.16 own words, 2.17 translate

`REWRITES` holds the fixed ones; own words are used as typed; translate uses the language field, which starts at the setting.
They work on the selection, else on the user's own text, else they ask for text.

### 2.18 Composer menu

The common jobs of 2.14 to 2.17 run directly from the composer's menu.

### 2.19 Result

The result is shown before anything changes, with Replace or Insert, Copy, Try again, Stop and Back. One wrapping code fence
and stray `<text>` tags are removed. Replace is one edit, so Ctrl+Z undoes it.

## 3. AI services

Three kinds: OpenAI-compatible, Anthropic, and Claude on this computer.

### 3.0 Neutral history

All services read and write the same entries (`history.rs`), so a conversation can change service midway. `raw` keeps what one
service needs to replay its own turn, such as Anthropic's signed thinking blocks, which must go back unchanged.

### 3.1 Streaming and errors

- Server-sent events: line ends are normalised, `data:` lines of one event are joined, everything else is ignored.
- No total time limit. 180 s without any data ends the request. Stop is checked between reads.
- Redirects are followed only within the same origin, so a key never reaches another host. Plain HTTP is allowed only on
  loopback.
- An error answer is read up to 1 MiB and shown as `status: message`, cut to 500 characters.
- Keys are removed from anything stored, shown or sent on (`redact.rs`).

### 3.2 Anthropic Messages API

`POST <base>/messages` with `x-api-key` and `anthropic-version: 2026-10-21`, `max_tokens` 16000, streaming. Nothing else is
set: no temperature, thinking or cache fields.

- Its own turns go back unchanged. Turns from other services become text and `tool_use` blocks; an empty turn becomes
  "(no answer)". User messages in a row are merged.
- A 400 that names thinking is retried once without old thinking blocks; one that names effort once without effort. Nothing
  else is retried.
- `output_config.effort` is sent only for models that take it (`supports_effort`).
- Stop reason `refusal` is an error.
- Models come from `GET <base>/models`, up to 5 pages, `claude-` ids only; before that a built-in list is used.

### 3.3 OpenAI-compatible Chat Completions

`POST <base>/chat/completions`, streaming. The key is optional: Ollama and LM Studio need none. No temperature, `max_tokens` or
`tool_choice` is sent.

- Tool-call pieces are put together by `index`; missing ids are generated. A server that sends one whole message works too.
- `<think>…</think>` output is hidden, also when a tag is split over two chunks.
- A 400 that names tools makes mdmail repeat the request without them and remember that for this address and model until
  it closes.
- Models come from `GET <base>/models`: at most 2,000 ids and 4 MiB, without duplicates, control characters or models that do
  not chat.

### 3.4 Errors in plain words

401 and 403 point to the key, 404 to the address and model name, 429 to the quota, and a failed connection to the address. All
others show the service's own message. There is no automatic retry.

### 3.5 Claude on this computer

mdmail starts the user's own Claude Code (`claude.rs`); no key is stored and no helper is installed.

- **Approval:** the executable must be approved once with Test connection before it receives anything.
- **Isolation:** each run gets its own temporary folder with an empty working folder and the system prompt in a file. Claude
  Code's own tools, settings and slash commands are off; only mdmail's tools are allowed.
- **Tools:** Claude Code starts `mdmail --ai-mcp-bridge <port>` (`bridge.rs`), which reaches the running app over
  loopback with a random token taken from its environment. Calls use the same runner and cards as 5.2. A card may wait
  up to an hour.
- **Conversation:** a following turn resumes Claude's session. If that fails, or the earlier turns came from another
  service, the history is sent as a transcript with each tool result cut to 4,000 characters.
- **Stop** ends the whole process tree (`claude_process.rs`).

## 4. Setup

The settings are a list of connections, one of them the default (`config.rs`, where the storage format is described).

### 4.3 What is offered

A connection is usable when it is on and has what it needs: address and model for OpenAI-compatible, address and key for
Anthropic, nothing for Claude. The panel lists one entry per model. Hiding every model of a connection still leaves its
default.

### 4.4 Test and model lists

Test connection sends one fixed prompt with the values in the form, saved or not. Get models runs only when pressed, for all
three kinds, and keeps the old list on any error. For Claude it starts the approved program, asks for its models and sends no
user message.

### 4.5 The pick

In order: the entry asked for; another model of the same connection; the default connection with its default model; the first
usable one. The pick belongs to the open panel and is not saved.

**Keys** are in the OS keystore as `ai-<id>-key`, each bound to the origin of the address it was saved with. An imported or
synced address cannot receive an old key.

## 5. Tools

### 5.1 Risk

| Risk | Meaning | Off | Ask first | Automatic |
|---|---|---|---|---|
| `Read` | looks something up | runs, if lookups are on | runs | runs |
| `Ui` | changes only what is shown | runs, if lookups are on | runs | runs |
| `Change` | changes data | refused | asks | runs, with a "Did:" card |
| `Confirm` | sends mail or destroys data | refused | asks | **asks** |

A single call can ask for a card in every mode by setting `_alwaysAsk` while it is prepared. The model cannot set it:
arguments that start with `_` are dropped. No tool runs code or touches files on the computer.

### 5.2 Running a tool

1. The arguments are checked, the target is looked up and pinned, and the card is written from the pinned target.
2. After approval the target is read again. If it changed since the card, nothing is written.
3. The write carries `ifInState` where the server supports it.

**Time limits:** read 90 s, view 20 s, change 20 s, confirm 30 s, unless the tool sets its own. A change that timed out or was
stopped after it was sent is reported as "unknown, tell the user to check", never as failed, and one that was not sent as "nothing
was changed". At most 8 tool workers run at once, because a request already under way cannot be interrupted.

### 5.3 Shared rules

At most 100 messages per call. A result is cut to 60,000 characters. Folders are found by id, path or name, and their list is
kept for 60 s. Errors name the tool that would help.

### 5.4 Reading mail

`search_mail` without any filter looks at the last 30 days. Attachments are returned as text only when they are text.

### 5.5 Changing mail

Junk uses mdmail's own spam flow, which also moves the message, so every destination is resolved before the card. A move or copy
into Trash or Junk counts as `Confirm`.

### 5.6 Folders

Deleting a folder moves its mail to Trash and then removes the folder if it is empty.

### 5.7 Writing and sending

The card and the write use one prepared message (`src/assistant/tools/writing.rs`), and the details box shows all of it. Sending uses the same
journal and Undo delay as the Send button. If the server does not confirm, the assistant looks in Sent and does not send
again.

### 5.8 Contacts

Changes are made entry by entry on the JSContact card; the rest of the card is kept.

### 5.9 Calendar and tasks

The tools follow the editors (`src/cal_editor.rs`, `src/ui/repeat_dialog.rs`):

- **Occurrences:** `this` writes an override and `all` changes the series. `following` is allowed only for deleting; editing it needs
  the editor's journal. An occurrence must exist in the series.
- **Guests:** only on events the user organises. Adding, removing or emailing guests always asks, and the card names everyone
  who is emailed. At most 50 guests; names or addresses with invisible or direction characters are refused.
- **Reminders** are minutes before the start, or before a task's due time. Alerts in another form are kept and counted.
- **Repeating tasks:** ticking one off completes its next open occurrence.
- Text on a card shows invisible and line-break characters as `U+XXXX`.
- Fields of the other kind (a due date on an event) are refused, not dropped.

### 5.10 The window

`open_message`, `show_folder` and `open_address_book` change only the view.

### 5.11 JMAP

`jmap_request` is read-only. It refuses writes, anything about passwords, keys or sign-in, and message bodies.

## 7. Display

### 7.6 Markdown

`markdown.rs` turns an answer into a block tree while it streams. It accepts unfinished input and never fails. It covers headings,
lists with task boxes, tables, quotes, code and links, 12 levels deep. Pictures are shown as links and never loaded. Only
`http`, `https` and `mailto` links can be clicked. An `email` fence is its own block (2.7).
