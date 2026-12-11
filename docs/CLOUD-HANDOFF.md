# Cloud handoff: owner todos (2026-12-11)

For a Claude Code cloud session working on mdmail's owner todos. **Quick implementation only:**
reviews come later, from the owner and Fable, in the local session. The full todo text is in
`GAPS.md`, "Owner todos (2026-12-11)". Read `CLAUDE.md` first.

## Setup

- Repo: `https://github.com/Kaan88/mdmail` (public). The toolkit `markdown-shared-rs` is a public
  git dependency pinned in `Cargo.toml`. Leave the pin alone.
- Linux packages (from `.github/workflows/ci.yml`):
  `sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libxkbcommon-dev libfontconfig1-dev libfreetype6-dev libssl-dev pkg-config clang hunspell libx11-dev libx11-xcb-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxcursor-dev libxrandr-dev libxi-dev libxkbcommon-x11-dev libwayland-dev libdbus-1-dev libxdo-dev libayatana-appindicator3-dev`
- Before pushing: `cargo check --locked --all-targets` and `cargo test --locked` on the files you
  touched (whole suite if time allows). There is no Windows or macOS here, and no Stalwart account:
  CI on the pushed branch covers the three systems.

## Rules

- Start every branch from `main` **after the `v0.11.0` tag exists**
  (`git ls-remote --tags origin v0.11.0`). Before that, don't push anything.
- **One branch per todo**, named `todo/<slug>` (the slugs below). Keep each change small and
  limited to its todo. Don't refactor around it.
- **Push the branch and open a draft PR** titled after the todo. In the description, put what changed,
  what you could not check (anything visual, Windows/macOS only, or needing a live server) and one
  user-facing `CHANGELOG.md` line. Don't edit `CHANGELOG.md` itself, so the branches don't conflict.
- **Never merge, never tag, never push to `main`.** Don't touch the release workflow, the
  installer, the exe's version resource or `tools/write-hub-txt.ps1` (Hub compliance).
- Add a unit test where it is cheap (pure functions, label and menu builders). Don't add tests
  that need a window or a server.
- If CI fails on your branch, fix it. If a todo turns out bigger than "quick" (new subsystem,
  toolkit change), stop. Write what you found in the PR description and move on to the next.
- Plain, short commit messages ending with the `Co-Authored-By` line.

## Todos, in order

1. **`todo/copy-to-names`.** Copy to lists other accounts by GUID. `src/ui/window/copy_account.rs`
   `copy_targets` uses `login.clone()` as the label. Use the account's display name or address,
   as the sidebar does.
2. **`todo/not-spam`.** In the Spam folder the reader toolbar offers Spam. There it must be Not spam
   (`notspam`, already supported in `src/mail.rs`). Check the list's context menu and the shortcut
   too.
3. **`todo/reply-spacing`.** In a reply, the "On <date>, <name> wrote:" line sits directly under the
   typed text. Leave a blank line (or a gap) between the reply text and the attribution, in both
   the plain and the formatted composer.
4. **`todo/new-mail-scroll`.** Going back to a folder with new mail leaves the list scrolled
   where it was, so the new message is hidden above. On returning to a folder (or when new mail
   arrives while it is scrolled down), scroll to the top, or show a "new mail" pill that jumps
   there.
5. **`todo/task-row-menu`.** Task rows have no right-click menu. Add Bulwark's: Open (Enter),
   Mark as complete, Add subtask…, Due date ›, Delete (Del). Also let a task be marked complete
   from its row (today only the pane can).
6. **`todo/tag-row-colour`.** Add a Settings option to tint a tagged message's whole list row
   with its tag colour (Bulwark's behaviour), in light and dark, keeping selected/unread readable.
7. **`todo/reader-header-clicks`.** In the reader header only the star is clickable
   (`src/ui/reader_pane.rs` `Part` has no sender/recipient parts). Make the sender open a contact card
   (copy address, add to contacts, write to, mails from this sender) and "to me" expand the
   recipients.
8. **`todo/message-details`.** Add Bulwark's Show/Hide details panel under the sender header:
   - recipients and routing (from, to, sent, received);
   - identifiers (Message-ID, thread id);
   - properties (subject, size, type);
   - authentication (SPF, DKIM, DMARC, reverse DNS, pass/fail with domain);
   - spam analysis: verdict, score, level and header, from `src/spam.rs`, which already parses
     them. Add a "Spam Score 1.3 · ham" chip, and show whether Stalwart's AI (LLM) spam analysis
     reviewed the message.

   Build on #7 if it landed; otherwise do it standalone. Test the parsing with sample headers in
   unit tests.
9. **`todo/ai-long-mail`.** The AI assistant fails on long messages. Find the limit (body
   truncation, context size, fetch cap) and make long mail readable (chunk or trim with a note,
   rather than failing).
10. **`todo/ai-chat-persist`.** Going to Settings or another page closes the AI panel and loses the
    conversation. Keep the chat across page changes.
11. **`todo/files-markdown`.** In Files, preview `.md` with the toolkit's Markdown renderer
    (markdown-shared-rs `mdshared-md-render` / `mdshared-md-engine`, as mdview uses).
    `src/ui/window/files_preview.rs` already has `Kind::Markdown`. Adding the crates means a new
    git dependency at the **same rev** as the existing toolkit pin.

## Leave for the local session

- The window that stops drawing after Send (Windows composition layers; needs a dump).
- Calendar and task flicker, the event preview popover, the edit side panel and its full-view window,
  and the editor fields. The owner wants to see these as they're built.
- Image paste: waits for the toolkit's input-method support (Rich composer, `GAPS.md` Open 1).

## When done

List the branches and their draft PRs, with CI state and anything unchecked, in one comment on the
last PR, or in the session's final message.
