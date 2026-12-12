# Parity gaps vs Bulwark

mdmail serves one person using their own Stalwart accounts. Team and organisation features, and the
work the owner deferred, are archived in [docs/ARCHIVE.md](docs/ARCHIVE.md). The gaps below focus on
one owner with a few accounts.

[spec/parity.csv](spec/parity.csv) carries the row detail: on 2026-12-07 it reads 239 done, 8
partial, 55 deferred and 59 wont-do.

## Open

1. **Rich composer (L).** Formatting, links, inline images and pasted images in the composer on the
   toolkit, and an editing path for rich external drafts with CID parts [N-004, G-058]. Planned;
   waits for the toolkit IME part.
2. **AI panel accessibility (S).** The transcript supports selection and copy within a message,
   and the panel exposes messages, links and approval controls to AccessKit. High-contrast selection
   needs a toolkit opt-in. Screen-reader users focus an approval button and press Enter to use the
   existing hardware input guard [AI-M13].
3. **Packaging and updater (M).** The keyless updater reads stable releases from Hub's `hub.txt`.
   Loopback tests cover verified downloads, pending approval and withdrawn releases [G-088].
   To release, add the `## 0.5.0` heading and notes to the changelog and push the `v0.5.0` tag.
   The actual install and Hub's quit signal are post-release checks [G-087, G-088].
   See [RELEASING.md](docs/RELEASING.md).

The configured TextArea popup still needs a high-contrast highlight setting. Its stock-menu
accessor does not expose the configured popup [T-007].

## Settings that do part of what they say

A 2026-12-07 audit traced every Settings row to the code that uses it. The four rows that saved,
came back and did not act (Unread count on the taskbar icon, Show file icons, the Files layout and
sort defaults, and Remember Files Details visibility) are wired now; none is left.
`settings_wiring_tests::KNOWN_GAPS` is empty and lists any row the test can see that does not act.

## Backend with no screen yet

The crate allows dead code, so the compiler does not flag these. The 2026-12-07 pass wired Empty
trash (Files toolbar and palette, with the usual "Delete for good" question) and Upload folder
(palette). Each of the rest has code and tests but no entry point; wire one when its feature is
planned, or delete it:

- Startup crash guard and safe mode (`crashguard.rs`; nothing starts it, and only the avatar and favicon checks read it: review F56).
- Sign-out leftover sweep, mailto registration repair, whole-account mail export, export an event
  as .ics, Files cut/copy/paste and Duplicate, Contacts category rename and delete, rename an
  attachment, at-a-glance tiles, system notices.
- Settings keys read with no row: `showAccountDot`, `birthdayCalendarColor`,
  `calendarNarrowWeekAllDays`.

## Completed

- **Filterable folder destinations [T-003].** Message Move and Copy to account use the toolkit
  folder picker, including the list and reader cascades. Folder reparenting, Files Move and mail
  rule destinations use it too. Searches match accented names with or without diacritics.
  Reopening the same destination level in a cascade restores its query.

- **Menu and focus [T-005, T-007].** Address overflow passed the Set as primary and two-step Delete
  probes on loopback Stalwart. Calendar forms use the toolkit's dropdown dismissal and repeat
  handling. TextArea hosts the composer edit, spelling and writing menus, and the palette uses
  the toolkit's query edit menu.

## Future todos (owner decisions, 2026-12-05)

- **Visual signature editor (S) [G-024].** Add visual editing for signatures, currently edited as
  sanitised HTML source.
- **Windows IME hand check (S) [G-091].** Verify composition, candidate placement and caret
  geometry with a real Windows IME.
- **Font pass (S) [G-092].** Compare font sizes and weights with Bulwark by view on the hidden desktop.

## Owner todos (2026-12-11)

- Done in 0.12.0 (#28): **AI can't read long emails.** The AI assistant fails on long messages; find the limit
  (body truncation, context size, or a fetch cap) and make long mail readable to it.
- Done in 0.12.0 (#32): **Leaving Mail loses the AI chat.** Going to Options or another page closes the AI panel and
  the conversation is lost. Keep the panel's chat across page changes.
- **Calendar and tasks are the jankiest part.** Marking a task complete in its pane makes the
  calendar and the pane flicker several times while it works. Tasks can't be marked complete
  from the task items themselves, only in the pane.
  **Still open after 0.12.0** (owner, 2026-12-11, screen recording
  `Videos\Screen Recordings\2026-12-11 22.53.17 mdmail.mp4`): the flicker remains on Calendar and
  Tasks whenever an action happens. Ticking a task's circle (new in 0.12.0, #29) gives no
  feedback or animation: the task is ticked and disappears at once. Follow Bulwark's tick
  (the check fills, the row stays a moment struck through, then moves to Done). The owner dislikes
  Bulwark's here too (only a red outline on hover; a misclick sends the task to the bottom).
  Proposed: the ticked task stays in place, filled and struck through, for about 4 s after the
  last tick (clicking again unticks it there, and further ticks restart the wait), then the ticked
  tasks move to Done together; a "Task completed · Undo" toast; a hover outline on the circle.
  Owner approved this design (2026-12-11). Single click
  on an event still does not open the preview popover, and double click does not open the side
  panel: both below are still to do.
  **Copy Bulwark's behaviour** (owner, 2026-12-11, replaces "both as a window"):
  - *Event, one click:* a preview popover beside the event: colour, title, date and time with the
    duration ("3 hr"), calendar, description, "Add a note…"; icons edit, delete, print, more, close.
  - *Event, edit:* a side panel ("Edit event"); its full-view button turns it into a window (and
    back). Fields: title, all-day, start/end date and time, time zone, recurrence, show as,
    visibility (with its hint), status, colour (calendar colour or a swatch, custom +), location,
    meeting link, participants (address or contacts search), reminders (add / use calendar
    defaults), description, attachments; footer delete, duplicate, Cancel, Save.
  - *Task, edit:* side panel only, no full view. Fields: title, description, add subtask, due date
    with "Include time", recurrence, priority, status, reminder; Delete, Cancel, Save.
  - *Task row right-click menu (done in 0.12.0, #29):* Open (Enter), Mark as complete, Add subtask…, Due date ›, Delete
    (Del). mdmail's task rows have no context menu.
  - Compare mdmail's event and task editors field by field with the above and add what is missing.
- Done in 0.12.0 (#27): **Spam folder shows "Spam", not "Not spam".** In the Spam folder the reader toolbar still offers
  Spam; there it must be Not spam (`notspam`, which mail.rs already supports).
- Done in 0.12.0 (#35): **Bulwark's "Show details" is missing.** Bulwark's sender header has Show/Hide details: recipients
  and routing (from, to, sent, received), identifiers (Message-ID, thread id), message properties
  (subject, size, type), authentication (SPF, DKIM, DMARC, reverse DNS, each pass/fail with its
  domain) and a spam analysis block (verdict, score, level, header). mdmail's reader has only the
  sender-check warning's Details (`reader.rs:558`).
- Done in 0.12.0 (#35): **Spam score not shown.** `src/spam.rs` reads the spam headers and gives a verdict but the reader
  doesn't show it. Integrate it into the details (Bulwark: chip "Spam Score 1.3 · ham", and the
  Spam analysis block), and show whether Stalwart's AI (LLM) spam analysis reviewed the message.
- Done in 0.12.0 (#26): **Copy to lists other accounts by GUID.** The message context menu's Copy to submenu names each
  account by its internal login id (`copy_account.rs` `copy_targets` pushes `login.clone()` as the
  label) instead of the account's name or address. Show the name/email the sidebar uses.
- Done in 0.12.0 (#33): **Reader header: only the star is clickable.** The sender's avatar, name and address, "to me" and
  the date do nothing (`reader_pane.rs` `Part` has no sender/recipient parts; never built, not a
  0.11 regression). Bulwark: the sender opens a contact card (copy address, add to contacts, write
  to, mails from this sender), "to me" expands the recipients/Show details panel (see above).
- Done in 0.12.0 (#31): **Reply: no space above the quote line.** In the composer the "On <date>, <name> wrote:" line
  sits directly under the line being typed ("Hi Ankita,"). Leave a blank line or a gap between
  the reply text and the attribution line, as Bulwark and other clients do.
- ~~Coloured tagging option.~~ Already there: Settings › Message list › "Tint list rows by tag
  colour" (`tintListRowsByTag`, off by default; 12% tint of the first tag's colour).
- Done in 0.12.0 (#34): **Markdown viewing in Files on the toolkit.** In the Files section, preview `.md` files rendered
  with the toolkit's own Markdown renderer (markdown-shared-rs `mdshared-md-render` /
  `mdshared-md-engine`, as mdview uses) instead of as plain text or in the web view
  (`files_preview.rs` already has `Kind::Markdown`).
- **Image paste.** Pasting an image (screenshot or copied picture) into the composer puts it in
  the message as an inline image. Part of the Rich composer item (Open 1, [N-004, G-058]); the
  owner asked for it on 2026-12-11.
- Done in 0.12.0 (#30): **New mail scrolls into view.** Going back to a folder that has new mail leaves the list
  scrolled where it was, so the new message stays hidden above. When new mail arrives in a folder
  that is scrolled down (or on returning to it), scroll to the top, or at least show a
  "new mail" pill that jumps there.
- **Window stops drawing after Send (Windows, seen on a pre-0.11 test build).** After sending, the
  window froze on its last frame: the "Message sent. Undo 4 s" toast's countdown stopped, the
  reader showed its grey skeleton bars, and Windows did not mark the window as not responding (so
  the message loop ran; only drawing stopped). No hang or crash report was logged for it. Suspect
  the reader's page hold or the layer frame hold (`win_layer.rs` `hold_layers`) not releasing
  while the composer closes and the undo toast animates; the review fixes added a page-hold wake
  (`Timer::PageHold`) after that build. Next time: leave it frozen and take a dump
  (`procdump -ma <pid>`) to see the UI thread.
- **AI panel toggle needs two clicks after another page (owner, 2026-12-11, after 0.12.0).** The
  panel staying open across pages (#32) is wanted, but coming back to Mail from another page, the
  rail button that opens and closes the assistant drawer takes two clicks to close it: the
  button's state and the panel's disagree after the return (`ai.open` vs the kept panel,
  `assistant_panel.rs`, `Shell::after`).
- **Spam score: copy Bulwark 1:1 (owner, 2026-12-11, after 0.12.0).** mdmail shows the chip
  ("Clean · -3.40") in the header next to "to me" on every message; the owner doesn't want it
  there all the time. Bulwark shows no chip in the collapsed header. Its Show details is a two-
  column panel:
  - left: *Recipients & routing* (From with name over address, To, Sent, Received),
    *Identifiers & threading* (Message ID, Thread ID, monospace), *Spam analysis* (Verdict pill,
    Score, Level stars, Header);
  - right: *Authentication & security* as green pass chips with their domain (SPF, DKIM, DMARC
    with its policy, Reverse DNS with the IP, and "Spam Score 1.3 · ham" as one of the chips),
    *Message properties* (Subject, Size · type).
  Header line: "To: <address>" and "^ Hide details". Move the chip into the details and match
  this layout (the owner's screenshot of Bulwark, 2026-12-11).
  **Owner's answer:** keep a header chip only when the verdict is spam; every score stays in the
  details.
- Done in 0.13.0: **Smarter completion and name-aware spell check (owner, 2026-12-11).**
  - *Completion:* Gmail-like ghost text for the owner's common replies and phrases ("I'm
    available …" and the like), learned from their own sent mail. Build on `src/smart_compose.rs`,
    which today completes only greetings and sign-offs and learns which ones the owner uses from
    sent mail in memory, keeping only counts (`compose-style.json`). Extend it to frequent
    sentence starts and whole short replies (n-grams or phrase counts from sent mail, ranked by
    use and by the message being replied to), keeping the same rules: local, no network,
    counts only, Tab to take, Esc to drop.
  - *Spell check:* don't underline names. Treat the names of the people in To and Cc, the
    sender and quoted senders, the address book, and capitalised words the owner writes often in
    sent mail as known words (`src/rte/spell.rs` `misspelled`, next to the profile dictionary and
    `ignore`).
  - *Owner (2026-12-11):* no AI for either. The learned data is backed up by device sync like
    other settings: extend `compose-style.json` (already synced, `device_sync/local.rs`) and keep
    learned names beside `spellingDictionary` (already synced), not in a new unsynced file.
  - **Open after PR #42 review:** concurrent edits to the same learned count are last-writer-wins
    in device sync. Two devices can undercount a phrase, reply, or name they both observed.
  - **Later, from PR #42 re-review:** a cached copy of a message can count again if delayed
    direct learning runs after the cache scan. Deduplicate those observations.
  - **Later, from PR #42 re-review:** prevent sync apply from recreating a secondary login's
    files if that login is removed mid-sync. Review compaction of paused or unmatched streams
    and replay from offline devices after deletion stamps are compacted.
  - **Later, from PR #42 re-review:** avoid repeating spelling context scans after ordinary
    body edits, and tune the street-address filter for additional formats and false positives.
  - **Later, from PR #42 third review:** the HTML tokenizer can misread an unquoted
    `<blockquote cite=...>` URL ending in `/` as a self-closing tag. Cover that form in cached
    Sent quote extraction.
  - **Later, from PR #42 third review:** cached Sent messages lack a sending identity ID.
    When identities share an address, matching by sender can select the wrong signature.
  - **Later, from PR #42 third review:** review migration of experimental learned-name
    records from literal to hashed keys. Learned names are new in PR #42, so released builds
    have no legacy literal records.
  - **Later, from PR #42 third review:** check ghost placement for centred and styled text.
- **Hub or the installer can't close mdmail (owner, 2026-12-11).** During an update the window
  goes away but the mdmail process stays until it is killed in Task Manager; then the install
  goes on. **Cause (reproduced 2026-12-11 on main):** winit's hidden helper window (class
  `Winit Thread Event Target`, which `EventLoopProxy` posts to) is marked visible, so Hub's
  `WM_CLOSE` to every visible window reaches it too (.NET's `Process.MainWindowHandle` even picks
  it as the main window). `DefWindowProc` destroys it, and from then on every `Proxy::send` is
  lost while the UI thread waits idle. The main window only hides to the tray, and the installer's
  quit signal (`Local\mdmail.Quit.<pid>`, `Stopmdmail` in `packaging/inno/mdmail.iss`) posts
  `Msg::Quit` through the dead proxy, so nothing quits. The installer can't go on until the
  process is killed. A `WM_CLOSE` to the main window alone followed by the quit signal exits in
  0.5 s; one to the helper window, alone or with the main window, never exits (scratch test
  `closetest.ps1`). **Fix:** swallow `WM_CLOSE` on the helper window (subclass it in the toolkit's
  Windows host, so mdview, mdedit and the other toolkit apps under Hub are covered too; or in
  `src/platform/win.rs` for mdmail alone). As a backstop, `start_quit_listener` could post to the
  main window itself rather than through the proxy.
- **Search results act with the open folder's role.** While searching, Delete, Archive's label and
  the shared-account permission check use the open folder's role, not each message's own folder
  (Fable, #27 review). Example: deleting an Inbox result while searching from Trash counts as a
  permanent delete. #27 fixed this for Spam/Not spam only (toolbar, `!`, selection bar, palette).

## Later (review follow-ups from the 0.12 todo PRs, 2026-12-11)

Low items from the GLM-5.4, GPT Pro and Fable reviews; none blocked a merge.

- **Copy to (#26):** none left.
- **Not spam (#27):** none left beyond the search-role todo above.
- **AI with long mail (#28):** none left.
- **Task menu (#29):** right-clicking the circle (TaskBox) opens the menu without the Due date
  arrow; the write permission is captured when the menu opens.
- **New mail scroll (#30):** `contacts_view.rs` compose and other direct `view = RailItem::Mail`
  paths skip `mail_page_returned`; returning to Mail during a pending push or sync is untested.
- **Reply spacing (#31):** the draft round-trip test now ignores every empty paragraph, not only
  the added one; the plain-text composer loses its "Write your message" placeholder on a reply; a
  reply sent without typing starts with two blank lines; a reply reopened from Drafts loses the gap.
- **AI chat across pages (#32):** after a sync reset hides the assistant, focus can stay on the
  closed panel; one test only checks anything when no assistant is set up; the "Return to Mail"
  refusal text reads oddly when already in Mail.
- **Reader header (#33):** the draw-side `to_w` in `draw_sender_header` lacks `.max(1.0)`; the
  sender shows a hand cursor while the message loads but a click does nothing; in a conversation
  the expanded To/Cc text runs to the card border (ignores the 15 px inner pad).
- **Markdown in Files (#34):** dead `#anchor` and relative links still show a hand cursor; a link
  opens on release even if the press started elsewhere; absolute local image paths are read from
  disk; the page is parsed and first laid out on the UI thread (one very large block can stall
  briefly); the scroll position jumps when the width changes; syntect grows the binary.
- **Show details (#35):** the spam banner still reads every spam header in the message, so a
  planted header can raise it; conversation cards no longer show a spam chip; a server whose SMTP
  hostname has a different registered domain from the JMAP URL gets no chip; demo mode loses its
  chip (demo headers have no Received); in a conversation a click on the open card's details text
  collapses the card, and detail values (Message-ID) can't be selected or copied; "Reported by"
  can name the wrong header; a bare SPF result is labelled "SPF (HELO)"; Bcc-only mail has no way
  to open the details.
- **Spam reading, same-server limits (#35, Fable):** the trusted top run accepts any `X-Spam*`
  name, while Stalwart's ingest writes only `Delivered-To` and `X-Spam-Status`; a user of the same
  server sending over JMAP from an unsigned domain can put `X-Spam-Score`, `X-Spam-LLM` or
  `X-Spam-Result` first and have it read (and `X-Spam-Score`'s word wins over the server's
  `X-Spam-Status: Yes`). Narrow the run to the two names or prefer `X-Spam-Status`. The chip for
  JMAP own-account mail still needs a score header in the top run (ingest writes none). No test for
  current `X-Spam-Status: Yes` with an old numeric `X-Spam-Score`.

## Archived and deferred

- **Team and organisation features.** Shared mailboxes, shared calendars and address books, file
  sharing, meeting invitations and RSVP, server change notices, contact groups and mailing lists,
  organisation classification labels, the External sender chip and external-recipient warnings,
  outbound phishing reports, composer @mentions, calendar out-of-office blocks, the push relay URL,
  fine text spacing, the colour-blind palette and contrast, printing leftovers and
  contact activity: [docs/ARCHIVE.md](docs/ARCHIVE.md) lists one group each (A-Q) with its parity
  rows and the revert commit.
- **Kept from those groups.** A message marked `$phishing` keeps its warning and blocked links
  [G-049]. Priority, previously stored draft label data, recipient autocomplete and smart compose,
  auto-reply templates and the personal Files pages all stay.
- **Still deferred** (ARCHIVE.md, "Deferred planning"): grammar proofreading, the Compose button
  placement, the theme gallery and custom theme import, Settings and menu text scaling, and
  checks of the macOS and Linux port on real desktops. The port itself is done (builds, release
  assets, self-update, Keychain and Secret Service, Launch Services handlers, WKWebView and
  WebKitGTK mail); the remaining checks are in [docs/PORTING.md](docs/PORTING.md).
- **Cut, not coming back:** see [docs/FEATURE-CUT.md](docs/FEATURE-CUT.md) (plugins, offline and
  outbox, i18n and time zone, admin writes, delegation and Pro, Files sync and WOPI, pop-out
  windows, app lock, grant management, Find a time, list columns, tabs, the server directory
  browser and the Contacts Schedule action).

## Check

Recorded by earlier audits (2026-11-24 notes and the v33 parity re-check) and not verified again
since; check before planning work on them.

- **Composer priority** [G-077] is still a partial row: priority is built, what remains is not
  written down.
- **Spell check while typing** [G-078, S-keyless-040] is partial: local spelling works; the
  proofreader walk is the grammar work deferred above.
- **Notifications:** only the active login notifies; other signed-in logins update their counts
  silently.
- **Trusted senders:** reply recipients are not trusted on send, and a session that is not
  remembered does not file this computer's list into the address book.
