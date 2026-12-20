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
3. **Packaging and updater (M).** The keyless updater reads stable releases from Hub's `hub.txt`;
   Hub installs and updates the Windows build, and the macOS and Linux builds update themselves.
   Release steps are in [RELEASING.md](docs/RELEASING.md) [G-087, G-088].
4. **Reset a sign-in client while signed out (S).** The repair screen has no control to clear a
   bad saved sign-in client. Leave the username blank and use browser single sign-on to get back
   into the account, then clear the client in Password & sign-in [#44, L1].
5. **Missing Bulwark and Stalwart features (for later).** 68 numbered candidates from the settings
   audit, none picked yet: [docs/MISSING-FEATURES-2026-12.md](docs/MISSING-FEATURES-2026-12.md).
6. **Settings fixes leftovers (S).** Rare cases left after the Fable reviews of #47–#52:
   - Trusted senders: under the Block policy, "Always from this sender" can be blocked again if the
     address book read lands first. A failed book read of the previous account can show its warning
     in the new session. Nothing re-reads the book when contacts change on the server [#47].
   - "Tell accounts apart": a Bulwark `true` shows as "Coloured dot" in the select, while the list
     draws a tint. A selection still under a legacy alias key isn't seen by Inbox sync until
     `migrate_all_folders` runs [#48].
   - "Use defaults" for All mail folders doesn't travel through Inbox sync; another device's next push
     brings the old selection back, as with the other per-account lists. It needs an explicit reset
     marker on the wire. Pinned in a test [#48].
   - No test that every key whose "This device only" switch changed is covered by the one-time
     upgrade (`deviceSync.switchesByPage`) [#49].
   - After a refused forwarding change, typing the stored address back hides an unsent Keep in inbox
     change from the unsaved-changes warning. Re-reading Out of office replaces a typed, unsaved
     forwarding address with the stored one, by design
     (`a_typed_forward_address_gives_way_to_the_stored_one`) [#51].
   - Page aliases such as "admin" and "retention" still open their whole page, not a row [#52].
   - A Settings text field can still be holding a primary press when Shift+F10 opens its edit
     context menu. Releasing over an enabled item can run it without a new menu press. Keep the
     outstanding press with the field and preserve fresh clicks and keyboard selection [#70, R6-3].
7. **Same-folder mail drag caption (S).** From a combined view, dragging mail onto the folder it
   already occupies can show “Move to Inbox.” Releasing reports “Already in Inbox” and moves
   nothing. The drag caption and highlight should use the same move eligibility as release
   [PR65-12].
8. **Sender overlap with Star (accepted Low).** A quick click aimed at the sender can star the
   message when the hover-revealed Star button has already painted over the text. Star and the
   read toggle respond immediately for pointer triage [PR65-23, PR65-24].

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

- **Reader details and spam analysis (0.13.0, #33 and #35).** Show details has two columns with
  selectable values, authentication chips, spam scores and the Stalwart AI review. The collapsed
  header shows a verdict-only chip for spam. It shares the trusted spam verdict with the banner.
  Stalwart's SMTP checks stay trusted through the ordered fields before `Return-Path` or the next
  `Received` hop. `X-Spam-Status` takes precedence over legacy score headers. Local delivery with
  a bare `No` is shown as clean and not scanned. Reader security and banner actions use the
  message's account. Complete recipient lists are selectable, and clicking a detail value keeps the
  conversation card open. Expanded recipients respect the card inset and clear the action buttons.
  The sender menu becomes active after loading.

- **Filterable folder destinations [T-003].** Message Move and Copy to account use the toolkit
  folder picker, including the list and reader cascades. Folder reparenting, Files Move and mail
  rule destinations use it too. Searches match accented names with or without diacritics.
  Reopening the same destination level in a cascade restores its query.

- **Menu and focus [T-005, T-007].** Address overflow passed the Set as primary and two-step Delete
  probes on loopback Stalwart. Calendar forms use the toolkit's dropdown dismissal and repeat
  handling. TextArea hosts the composer edit, spelling and writing menus, and the palette uses
  the toolkit's query edit menu.

## Future todos (owner decisions, 2026-12-05)

- **Stalwart 1.3.0 scheduling objects (maybe, low priority; owner 2026-12-14: no personal use).** Stalwart
  1.3.0 added booking pages (`x:BookingProfile`, `x:BookingPage`, `x:Booking`, computed `x:BookingSlot`),
  meeting polls (`x:Poll`, `x:PollResponse`) and video meeting providers (Zoom, Jitsi, BigBlueButton and
  others). Calendar could list your booking pages and incoming bookings and vote on polls. Not for the next
  release; only if someone asks for it.
- **Servo reader.** Shipped on Windows in 0.16.0 as an opt-in message engine (#73); Linux and macOS
  are in progress. The plan and the spike notes are in [docs/SERVO-READER-PLAN.md](docs/SERVO-READER-PLAN.md).
- **Visual signature editor (S) [G-024].** Add visual editing for signatures, currently edited as
  sanitised HTML source.
- **Windows IME hand check (S) [G-091].** Verify composition, candidate placement and caret
  geometry with a real Windows IME.
- **Font pass (S) [G-092].** Compare font sizes and weights with Bulwark by view on the hidden desktop.

## Owner todos (2026-12-20)

- **Pasted Excel tables that look as in Excel (as Gmail does).** Today every column gets the same share of the
  editor (`column()` in `src/ui/composer_rich.rs`), so long text wraps and the table gets tall, and the cells'
  look is dropped. After 0.19.1, in this order:
  1. Column widths from `<col>`/`width`, in proportion, shrunk to fit the editor, and written to the sent HTML.
  2. Cell look: background and text colour, bold, font size, borders, alignment, kept through editing, drafts and
     sending, and readable in dark mode. Excel puts most of it in `<style>` classes (`.xl65`) outside the copied
     fragment, and the clipboard code hands over only the fragment, so read the whole "HTML Format" data.
     `Kind::Cell` has no place for a cell's look yet.
  3. Merged cells that really span (a later step).
- **Paste from Word and web pages with a real HTML parser (owner, 2026-12-20: for the release after 0.19.1).**
  Pasting only: `html5ever` reads the copied page and its styles, and hands clean HTML to today's importer.
  Drafts, quotes and signatures keep the importer as it is.
- **Cache avatars better.** mdmail already keeps sender pictures on disk for each account
  (`src/avatars.rs`, `src/avatars/disk.rs`): photos and favicons for 14 days, brand logos (BIMI) and "no
  picture" answers for 1 day, up to 32 MB. What still makes a known sender show initials first, from
  reading the code (the owner sees the initials for a moment, 2026-12-20; how long is not measured):
  - An expired picture is dropped and fetched again, and the start-up sweep deletes it, so initials show
    until the new one arrives, or for as long as the PC is offline. Keep showing the old picture and
    replace it in the background (a brand logo not past its certificate's end).
  - After a restart each sender's sources are tried one after another (brand logo, Gravatar, favicon),
    each on a worker thread, and the web sources wait until contacts have loaded. Remember which source
    answered last, and read the disk cache before the first list is drawn.
  - Junk, failed-DMARC and the remote content settings must still decide first, before any kept picture.

## Owner todos (2026-12-18)

- Later (#137 review): the composer test accepts "Send later" already lit by the pointer without
  proving Down moved (require Down to move away first); `start_live_app` skips `warm_up_webview2`;
  a failure only at cold start is logged by the warm-up and not failed on its own; GAPS' wording that
  the runner's cold start takes "most of the 15 s" overstates the measured 6.5 s (concurrent starts
  are the likely cause, not proven).

## Owner todos (2026-12-14)

- **Preview PDFs and other attachments from the reader.** Files already previews PDFs, images,
  HTML, .eml, Markdown and text in the app, and hands audio, video and SVG to another app
  (`src/files_view.rs`: `preview_kind`, `preview_start`, `load_preview`). The reader's attachments
  (`src/attachments.rs`) only get image thumbnails, so a PDF attachment has to be saved and opened
  elsewhere. Reuse the Files preview for mail attachments: opening an attachment shows the same
  preview, with the same size caps and the same kinds left to another app.
  Owner 2026-12-18: approved, with other formats too; in progress.

## Owner todos (2026-12-11)

- Done in 0.12.0 (#28): **AI can't read long emails.** The AI assistant fails on long messages; find the limit
  (body truncation, context size, or a fetch cap) and make long mail readable to it.
- Done in 0.12.0 (#32): **Leaving Mail loses the AI chat.** Going to Options or another page closes the AI panel and
  the conversation is lost. Keep the panel's chat across page changes.
- **Calendar and task editors.** The main editors shipped (event editor #41 in 0.13.0; task panel
  `src/ui/task_panel.rs`); the owner accepted on 2026-12-18 that the task panel saves each change at once
  (no Cancel/Save). Still open:
  - Later: Verify the default-reminder source. The editor shows the calendar's current defaults.
    The local scheduler still uses the server's stored copy for events using calendar defaults
    when one exists. Changing that precedence needs verification of Stalwart's acknowledgement
    and default-alert IDs.
  - Later: Normalize surrounding whitespace in guest names and rebase one-off guest overrides when splitting a series.
  - Later: Preserve the intended instant when moving or duplicating an event in the repeated hour at the end of daylight saving time.
  - Later: Verify which saved occurrence or series should supply the copy when Duplicate first saves a recurring event.
  - Later: Handle attachment ID collisions when another edit adds a link while the editor is open.
  - Later: Bound the alarm expansion padding budget and handle active exceptions to cancelled master events.
  - Later: Add a keyboard shortcut for event previews and review when the editor labels its action Save or Save and send.
  - Later: Handle movement within the same agenda row.
  - Later: Track preview and editor deletes separately when both target the same occurrence, so each completion reaches the originating action.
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
- Done in 0.12.0 (#30): **New mail scrolls into view.** Going back to a folder that has new mail leaves the list
  scrolled where it was, so the new message stays hidden above. When new mail arrives in a folder
  that is scrolled down (or on returning to it), scroll to the top, or at least show a
  "new mail" pill that jumps there.
- Done in 0.13.0: **AI panel toggle needs two clicks after another page.** The rail and reader
  drawer buttons use the panel's open state, so the first click closes it after returning to Mail.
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
- Done in 0.13.0: **Hub or the installer can't close mdmail (owner, 2026-12-11).** During an update the window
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
  `closetest.ps1`). **Fix:** mdmail subclasses the helper to ignore `WM_CLOSE` and preserves the
  visible style winit needs during native modal loops. The installer signal and draft-save
  completions wake the main window directly, even when the proxy target is gone. A failed draft
  save requires explicit confirmation before mdmail can discard unsaved changes and quit.
- Done in 0.13.0: **Search results act with the open folder's role.** Delete and shared-account
  permission checks use each result's own mailbox, including in mixed selections. Archive
  offers Restore or Move to Inbox when the selection shares the corresponding folder role.

## Next release (0.16.0, owner decisions 2026-12-14)

- **The 9 fixloop proposals are approved** (`docs/mockups/rd-index.html`, "Fixloop proposals"): keep reading when
  the window narrows, ~~combined mailboxes in their own group~~ (done: `fx-mail-sidebar-groups`, #77), ~~a meeting card built around the next action~~
  (done in 0.16.0, `docs/mockups/fx-cal-meeting-card.html`, #79), a Tasks
  workspace that fits the window, ~~Compose in a window of its own~~ (done: `fx-compose-window`, #91),
  ~~pictures and code in the body~~ (done: `fx-compose-rich-body`, #106), ~~the smallest compose window~~ (done: `fx-compose-compact`, #105),
  ~~AI approval in a narrow window~~ (done: `fx-assistant-approval-compact`, #90), and ~~where settings are stored~~ (done: `fx-settings-storage-statement`, #93).
  - Done in 0.16.0 (#80): **A Tasks workspace that fits the window** (`docs/mockups/fx-tasks-responsive.html`). Two panes
    when the list keeps 324 px beside the 340 px detail, otherwise a single detail view with Back; in lists narrower
    than 440 px (scaled with text size) the due date chip and High-priority flag move to a second line under the title;
    the open task keeps its selected fill, accent bar and bold title while open and after Back (with a one-shot flash
    and preserved scroll position); live title, notes and priority edits follow in the list row.
- Done in 0.16.0 (#75): **Left-aligned Settings.** The seven redesigned pages (Account, Password & sign-in,
  Folders & tags, Out of office, Calendar, Contacts, Filters) use the same left inset as the older pages and keep
  their narrower column; later redesigns start left-aligned.
- Done in 0.16.0: **vCard fidelity.** Export and import now preserve the link between job titles/roles and
  organizations via vCard property groups; calendar addresses (`CALURI`/`FBURL`/`CALADRURI`), public keys (`KEY`),
  directory URLs (`ORG-DIRECTORY`/`SOURCE`) and personal info (`HOBBY`/`INTEREST`/`EXPERTISE` per RFC 6715);
  per-address `GEO` coordinates and `TZ` time zones on `ADR` parameters (plus vCard 3.0 top-level fallback); and
  nickname `PREF`/contexts/labels and organization contexts/units/sortAs. Older than 0.15.0 (fixloop #68 round 6,
  R6-3/R6-4/R6-6).
- Done in 0.16.0 (#76): **Keep reading when the window narrows** (`docs/mockups/fx-mail-narrow-reader.html`).
- Done in 0.16.0 (#75): **Smallest window (520 × 480).** Attach from Files keeps file names, Search filters keep
  their footer in the window, People rows no longer overlap a long address, and the phishing warning shows in full.
- Done in 0.16.0 (#93): **Where settings are stored** (`docs/mockups/fx-settings-storage-statement.html`).
- Done in 0.16.0 (#91): **Compose in a window of its own** (`docs/mockups/fx-compose-window.html`).
- Done in 0.16.0: **The smallest compose window** (`docs/mockups/fx-compose-compact.html`). Below 640 px,
  the actions and formatting fit on one row each. The recipient fields and file list scroll independently,
  and the missing-recipient message and full draft save note each have room at 520 × 480.

## Later (0.17 settings redesign reviews, 2026-12-16)

- Privacy (#109): the read-receipt drop-down is as wide as Remote content's (~265 px) because the toolkit has one drop-down width per page; a per-row width needs the shared toolkit.
- Composing (#110): the shared popup helper assumes overflow menus are at most 300 px wide (the inline Form does not expose the menu rect; a toolkit Form::menu_rect() would make it exact); overlays clip to the list rect, not its shadow; the band-splitting code exists twice (draw_wrapped_settings could use popup_cover).
- Message list (#111): an invalid retention value (e.g. "abc") and its error disappear when Show advanced settings is turned off; nothing is written, and leaving Settings still reports it.
- Appearance (#112): the theme cards sit outside a white box (toolkit row); a stacked dependent label (Custom colour at 520x480) loses its indent and disabled colour; rows whose help wraps at 520 px keep ~10 px extra space; mockup wording dropped "System accent follows your device colour".
- AI Assistant (#113): connection names and captions in the wide list are still cut with "…"; the API address help no longer says a blank address switches the connection off; in search results "Sync for this account" shows without its storage note.
- Backup & sync (#114): with Show advanced settings off and "AI API keys: this device only" on, the passphrase rows disappear and the switch that explains why is hidden; in a real 520x480 window at Normal text the Sync account always uses the "address on its own line + Change" layout; its 520x480 tests draw a 520 px page, not the real window's narrower column.
- Recover deleted items (#115): a wrapped item name sits about 45 px above its Restore button (the button row keeps an empty label line); the 520x480 test draws a page, not the real window. ("Sign in again…" now repairs the sign-in instead of signing out first.)
- Settings flows phase 1: compact Back and Ctrl+Page Up/Down put an open editor's text aside (as a sidebar page change does) rather than asking, and leaving Settings asks with the list.
- General (#109): at 520x480 the Date format help drops under the controls (shared layout).

## 0.18: owner todos (2026-12-17)

- **Switching messages: header and page do not always change in one frame.** c18-switch-speed
  (#128) removed the empty body (a cached message waits out of view while the message on screen
  stays; kept pages in `ui/webview/warm.rs`; measured with `tools/flicker/switch_speed.py`), but
  the owner's requirement (header and body change together, no partial frame) is not fully met:
  - WebView2 composes its page separately from the window: the window shows the header after the
    page reports, three animation frames after it went on screen, that it was drawn (`fronted`).
    About one frame shows the old header over the new page in most switches (the accepted interim
    limit; a snapshot or composition transition would be the real fix). The opposite, a new header
    over the old page, breaks the requirement: none in two runs of 15 switches on an idle machine after review round 4 (2 frames in round 3). Cause of the earlier 2
    frames (round 3, `fronted` after two animation frames): the second frame's callbacks run
    before WebView2's compositor has shown the first frame with the page, so the window could draw
    its header first; `fronted` now waits a third frame. When the WebView2 renderer itself stalls
    (measured with two CI jobs running on the machine: its posts came 600-700 ms late), the watch
    (`FRONT_WAIT_MAX`) opens the message with its page unconfirmed, and later switches open
    without waiting until a page is shown again: blank and mismatched frames then, as before
    this work.
  - Servo: the window holds Servo's frames back until it draws the header (`freeze`, Windows
    only: `MailWeb::holds_frames`). Linux and macOS Servo do not hold or report frames yet: there
    the header follows the page's acknowledgement, as with WebView2 (no frame is waited for).
    Between a wide page (the reader's full width) and
    a narrow one the page is laid out again at the new width after the header changes: one to
    three partial frames, in both engines.
  - Servo keeps only pages made ahead (a frame shown, hidden and shown again is not drawn again
    until its layout is asked for, `keepShown`); a page left is made again on return. Opening a
    remote-allowed message after a blocked one still reloads the whole Servo view (SL-03 gate).
  - Conversations (two or more messages) are neither kept nor waited for.
  - A page put on screen ahead of its header waits up to 400 ms (`FRONT_WAIT_MAX`) for its
    acknowledgement and Servo's frame; a shorter deadline is a follow-up. A waiting open is given
    up when the view is replaced only at its next use (`kept_view_check`), not at once.
  - A mail action key (Delete, Reply, Archive, Star, Mark read...) or the message's menu while its
    page is still being made opens it at once, half made: the reader's ground shows until the page
    is laid out (`key_acts_on_message`; navigation, Back, Escape, next unread and typed text never
    do). Commands should act on the waiting message without opening it visually; not done.
  - When the open message's frame cannot come back after a waiting open is given up (Servo, or no
    kept frame), its page is made again: a moment of its ground.
  - Later: the kept pages' decoded pictures and GPU memory are not bounded (see below).
  - Not covered by a test: a message opened by the watch while its page is on screen but not
    confirmed, then marked unread by hand (`u`) before the page shows. The held mark is dropped on
    any read or unread action (`drop_held_activation`); the demo cannot hold a confirmation back.
  - Later: Servo's held-frame report (`servo_frame_held`) carries no switch number: a frame of an
    earlier switch arriving late could count for the next (the page's number is checked, the
    frame's is not). `Unfronted` (the open message's kept frame could not come back) is ignored
    while another waiting open has started.
  - Later: the kept pages are bounded by HTML size, not by decoded pictures; WebView2 keeps kept
    frames drawn (opacity 0.001), so an animated mail kept keeps the GPU busy: measure the working
    set with large inline pictures and animated mail, and evict under memory pressure. Reading
    preference changes leave up to four stale kept frames until the next open; the first message
    opened while the view starts is never kept.
- **The system WebView draws the Amazon order mail ("Sipariş edildi", amazon.com.tr) dark while
  mdmail is light; Servo draws it light, as it should.** Likely, not yet checked against the mail's
  HTML: the light page never says `color-scheme: light`, the sanitiser keeps the mail's
  `<meta name="color-scheme">`, and `dark_mail::resolve_color_scheme_media` pins `prefers-color-scheme`
  only inside `<style>` blocks, so the WebView follows the Windows dark setting. Servo does not follow
  it. Fix so the light theme always shows a mail light (and the dark theme through `email_dark.js`).

## Later (0.18.0 release run, 2026-12-17)

- `tests/windows_shell.rs` (found and fixed in #137): in main CI 50127492216 and release run 50127497774, four switching tests (`a_waiting_open_*` and `a_waiting_unread_message_is_not_marked_by_go_to_keys_nor_after_u`) stopped at "WebView2 did not finish starting" (the 15 s `Timer::WebStart`). Those were the binary's first four tests by name, started together on a fresh runner, where WebView2's first start takes most of the 15 s. The same four took 15 to 20 s in the main and PR runs that passed, against 5.7 s locally (also with the process tree held to 4 CPUs). Each test had its own WebView2 folder (its own `LOCALAPPDATA` and profile), and `MDMAIL_DEMO_PREP_DELAY_MS` was not the cause (`reader_j_and_k_count_from_the_waiting_message` sets it and passed later in both runs). The binary now starts one page alone before any test's demo (`warm_up_webview2`, its time in the test output). `detached_compact_composer_at_minimum_size_keeps_send_note_and_more` (dialog null in the release run only) is still unexplained, since its menu path is synchronous; it now reads the row Down lit (`menu_lit`), steps on from a row the screen's real pointer lit, and waits for the dialog, so a failure shows which row was lit.
- **A cold start can leave a whole session without HTML mail (Windows)** (fixed in fx-webview-slow-start): a start slower than `Timer::WebStart` is now waited for (8 waits of 15 s) while the message shows as text, then dropped and tried again with the next open; only the third dropped start sets `rx.web_error` (`slow_web_start` in `reading.rs`).
- Settings window tests look for drawn text by colour with a 40-level tolerance. On Windows and Linux the RGB subpixel (ClearType) fringes of black text include pixels that close to the accent, so a band that misses its target can still pass there and fail only on macOS, which draws greyscale (how `a_filter_warning_wraps_with_its_fix_under_it` failed on macOS from #129 until it was fixed). Checks that look for accent ink should keep their band inside the control or banner that holds it.

## Later (0.18, WebView dark fix #127 follow-ups, 2026-12-17)

- Engine-level colour scheme on WebKitGTK, WKWebView and Servo (#127 sets WebView2's profile only; the page-level pinning covers mail CSS, but a permitted external stylesheet on Linux/macOS still sees the desktop scheme).
- A mail whose only scheme hook is an entity-encoded meta name (`color&#45;scheme`) skips the pass (the page's own `color-scheme:...!important` and meta still win).
- Returning from a Files HTML preview to the same open message can leave WebView2's profile light until the next message (matters only for permitted external stylesheets).
- A comment inside a replaced `color-scheme` value is dropped with the value (rendering unaffected); an svg `<style>` with `</style>` inside a CSS comment ends the scan early.

## Later (0.18 reviews of #128, #129 and #131, 2026-12-17)

Reviewers' notes left for later under the owner's bar (realistic problems were fixed before merging).

- **Switching (#128): an unread action can lose to an automatic read mark.** Marking a message
  unread from its list-row button while it still waits for its page clears `rx.held`, but the
  waiting open (`pending_open`) keeps `may_mark_read` and marks it read when it commits; a
  configured delayed read timer also survives an explicit unread action. Suppress the automatic
  mark for that message and cancel its delayed timer, matching by id (`reading.rs` around 1527 and
  2678, `window.rs` around 2794 and 7198).
- **Switching (#128): Ignore on a read receipt can be overridden.** With automatic receipts on, a
  timeout opens the message with receipts held, which can show the manual receipt banner; choosing
  Ignore before the page shows does not stop `held_activation` from sending the automatic receipt.
  Clear the held receipt on Ignore or manual Send, or hide the banner while a receipt is held
  (`reading.rs` around 1374 and 2270, `reader.rs` around 403-455).
- **Switching (#128): a timeout after cache eviction binds the held open to the old page.** If
  the waiting message leaves `bodycache` before `OpenHold` or `FrontWatch` fires, the open goes
  to a worker while `HeldOpen.seq` keeps the previous page's number: the automatic receipt can be
  lost, or a late `Revealed` of the old page can count for the new message. Bind at landing, with
  the reader's revision, or skip `mark_on_reveal` when the body was not cached (`reading.rs`
  around 1515-1538).
- **Switching (#128): account change and sign-out drop the held open only when they finish**
  (`clear_mail_view`); drop it when they start as well.
- **Switching (#128): a held open can activate with the reader hidden,** when its `Revealed`
  lands after a rail switch or the composer opens. Check the reader is shown, or drop the held
  open on those switches (`reading.rs` around 1004).
- **Switching (#128): the keyboard's Menu key** (`Event::MenuKey`) reaches `opens_pending` before
  `menu_key_as_shift_f10`, so it opens the menu on the message on screen instead of committing
  the waiting one first, unlike Shift+F10. Normalise it first (`window.rs` around 6404 and 6520).
- **Switching (#128): the unread test does not hold a confirmation back after the page is on
  screen;** add a fixture or a unit test for held open, explicit unread and a late reveal.
- **Settings Phase 2 (#129): the save-order test checks collection order only.** With three
  unsaved inline editors, `pop()` saves Calendar, Folders, Contacts (the behaviour before #129);
  the test's comment describes the opposite order. Fix the comment and test the actual order
  (`settings_page/registry.rs` around 510, `settings_page.rs` around 1596).
- **Settings Phase 2 (#129): the filter repaint test presses Edit only;** Delete shares the fixed
  path, so add a Delete case with the same repaint (`settings_page/window_tests.rs` around 2089).
- **Wide emails (#131): Home and End reset a sideways-scrolled wide email to its left edge** in a
  single message (scrolling with the wheel or keys keeps it).

## 0.18: Settings consistency Phases 2 and 3 (owner moved them out of 0.17, 2026-12-16)

- Done in 0.18 (branch c18-phase2): Phase 2, one page definition and one set of measurements: `src/ui/settings_page/registry.rs` holds one entry per page (a test fails if a page is missing), with one 744 px column, one row rule (11 px padding), one heading painter with an icon on every section, one Advanced tag, one switch size, one inline button height, one drop-down width rule and one box per section; tests draw every page in the real 520x480 and 1280x800 windows, light and dark, large text and with a menu open. The AI key field, the header and AI's title at 200% text, and Account captions at 200% are fixed with it.
- Phase 2, with markdown-shared-rs PR #408 (new `settings::Style` knobs, pinned): 31 px controls, 34x18 switches, 13 px semibold labels, 210 px fields and a 48 px least row on every page. Still the form's: a stacked control starts at the right, not under its label's left edge (no knob yet).
- Phase 2 follow-ups: at 200% text in the smallest window an account card's name (an address) still wraps beside its avatar a few letters a line, and four buttons' captions are wider than their row (Set up two-step sign-in, Create an address book's button, Contacts in other apps' Server settings, a filter condition's Remove; with a wider interface font such as DejaVu Sans also Password and Create an app password: the form's buttons do not wrap their caption, a toolkit change; the layout test names exactly these six, at 520x480 and 200% only); Password & sign-in's first box (Two-step sign-in, Password) has no heading of its own when signed in; a stacked label stands 13 px over its control (round 3: 8) because a note row cannot be shorter than its padding; one long choice (a folder path) widens every drop-down of its page up to 52% of the row; the New calendar button goes under its heading's title when the title does not fit beside it (it was held to 46% of the column).
- Phase 2 later (round 3 review): AI Assistant's tab strip stays 968 px on Assistant and Memory in a very wide window while their forms are 744; the Advanced sections of Security, Message list, Reading, Backup and Appearance are still found by their (fixed) heading text: give them keys in Phase 3; per-page hooks remain in decorate, more_menu_rect, Page::load and `inline_dirty_on` (flows, Phase 3), and `quantity_setting` keeps its keys; the open-menu test measures the menu's cover at scale 1 at 200% text (the cover API's own units; a zoomed measure reports the wrong rect); no pixel test yet for Calendar's wrapped description scrolling off; Security's sign-in badge keeps a fixed 160 px.
- Phase 2 later (round 4 review): Out of office's Unsaved badge can be clipped at some column widths (vacation.rs, the Forward to label's clip); a hidden calendar's "Hidden" status is covered by its four actions on hover at 520x480 / 200%; the narrow filter delete question is cut at about 176 px; Calendar's Edit hit box overlaps the colour dot by 1.5 px at 200%; dirty / save / discard dispatch is still outside the registry (Phase 3).
- Done in 0.18 (branch c18-phase3): Phase 3, one pattern per task: one delete dialog for every Settings delete (Composing's: the item named, Cancel first and focused, red Delete; Remove for a contacts category), worded by `settings_page/delete.rs`; one press creates (no "Confirm creation"); encryption on/off asks the careful question; Ctrl+S saves the open form on every page, Enter in a field writes nothing; the editors in rows are registry entries (`PageSpec::inline`: dirty, save, discard, refocus); filters in one white box; email templates in their own editor panel with × and Escape; closing the filter or template editor returns to its row; New template and Add address are the first row of their box; row menus end with a red Delete…; one word per command (Set as default, Retry, empty lists as sentences); General and Troubleshooting have a subtitle; progress words name the action (Restore requested., Loading more…); a wrong custom accent is refused beside its field.
- Phase 3 notes (M02/M03/M04 done): AI Assistant's wide view keeps Add connection under its connection list (its narrow list's row says Add connection), and credentials keep a visible Delete… per row (there is no Edit to pair it with). A form's footer cannot stack Cancel under its commit: the toolkit stacks only in a row 76 px high and a form row is at most 56, so with DejaVu Sans at 200% text in the smallest window "Cancel" beside "Create", "Save", "Change", "Turn on" or "Turn off" fills its row with the commit 3.5 to 10.5 px short of its padding (its caption still whole); a taller footer row in markdown-shared-rs would let it stack.
- Phase 3 later (M07/M08/M16): an empty folder name is still said in the status line and an empty calendar name beside the editor; a refused category rename keeps its text (M08 was already fixed by Phase 1) but has no Retry of its own; AI Assistant leaves Chat history out when its list cannot be read; Folders says it is loading in its heading's line where Contacts shows the state inside the box; signed-out Password & sign-in repeats its sign-in note per section.
- Phase 3 later, owner calls or larger changes: M10 (account scope: Composing templates, Privacy's trusted list and AI memory act on an account without the header chooser; adding the chooser changes which account those pages edit), M11 (cross-page links keep their own search handling; restoring the previous query, scroll and focus on return needs a navigation history), M12 (search ranking of exact action labels), M14 (Composing's three drop-downs are the approved mockup's; masked addresses keep Enable/Disable buttons, which act on the server at once, rather than a switch), M18 (Out of office keeps its instant reply switch and dates beside the drafted message; one edit-then-save flow for the whole reply changes when the reply goes live), L01 (ellipses: "New filter" and "Edit as code (Sieve)" open an editor without one, Out of office's "Edit…" opens in place), L04 (new profiles still start with Show advanced settings on; turning the default off would also hide them for every profile that never set it), L05 (sidebar pages and the Show advanced settings switch have no hand cursor or Tab stop of their own).
- Phase 3 later (round 5 review): Shift+F10 on a focused filter or calendar card scrolled out of view opens its ⋯ menu at the card's off-screen anchor (scroll the card in first); a new-folder draft re-anchored after its "Place inside" changed, whose old parent is then deleted, is not checked against the delete; a calendar delete can leave the keyboard on a heading it cannot rest on (focus the nearest calendar or New calendar); the out-of-office message's "Discard edits" and the forwarding "Discard" stay buttons of their own, not footer Cancels (they discard at once, where a Cancel asks, and Save forwarding is drawn inside the address row).
- Phase 3 later (round 6 review): the round 5 items above stay open (Out of office's two Discard buttons outside the footer, Shift+F10 on an off-screen card, the re-anchored new-folder draft, the keyboard after a calendar delete). The first Escape in the one field being typed in of Add address or New masked address puts its text back without a question (only the next Escape asks), and the same holds for a new app password, API key, password or two-step form whose only change is in the field being typed in; the narrow-footer test's exception is for DejaVu Sans only (named in `MDMAIL_TEST_UI_FONTS`, or Linux's system fonts). (Round 7: an account change or sign-out now asks Discard / Keep editing about them too.)
- Phase 3 later (round 7 review): while any Security job is on its way (`sec.busy`: a revoke, a key added), `security::discard_only_changed` and `credential_changed` report the password change, two-step form, encryption choice, New app password and New API key as unchanged, so leaving, quitting or changing accounts then drops their typing without asking (only the job's own form should be skipped); `test_fonts_are_dejavu` with no `MDMAIL_TEST_UI_FONTS` assumes Linux draws with DejaVu Sans without checking the installed fonts, so the narrow-footer exception can apply to another Linux font (or miss DejaVu elsewhere).
- Phase 3 later (final review of #134, a01e2b9b): Keep editing after an account switch asked from another Settings page returns to Password & sign-in without its server load starting (`server_ready` reset), and an active search can stop the page opening at all: clear an incompatible search, check the page opened and start its load before refocusing (`settings_page.rs` `refocus_form`, `settings_view.rs` around 490); when a template's save fails while typing made during it holds the close, the hold's "changes typed while it was saved" status replaces the server's error (keep the failure status when `settings_write_failed`); a general quit waiting on a template Save captures no editor session (only inline closes do), so a clean template editor opened meanwhile lets it go on, and `settings_tpl_session` is not cleared when leaving Settings, so a later quit can be held once by a stale session; a credential draft started while another form's quit-time Save runs escapes the final check (recheck discard-only forms before continuing the quit); the held-close test stops before the retry.
- Phase 3 left from the Phase 2 list: the Advanced sections of Security, Message list, Reading, Backup and Appearance are still matched by their fixed heading text; `decorate`, `more_menu_rect` and `Page::load` keep per-page branches Phase 3 did not touch.

## Later (0.18, Settings Phase 1 #118/#119 follow-ups, 2026-12-16)

- New masked address: an edit made while the address is still being created (after choosing Save in the unsaved question) is dropped when the creation succeeds; the address is created with the earlier text (server_settings.rs ~1849-1860, ~1690-1697, ~533). Disable the fields while creating, or keep the later edit. Deferred as High-but-unlikely (needs typing during the server round trip).
- Masked descriptions: reconcile after a lost acknowledgement when the refreshed list already matches; settle domain-only selection and its discard; queue a description save and a new-address save made at the same time.
- After a failed masked-description save from Quit, the kept field can sit below the view without the caret; scroll it into view and focus it.
- Sign out while a Settings write is running says "Settings are still being saved. Try again when they are saved." and needs a second try (accepted for 0.17; it protects the draft).
- Done in 0.18 (Phase 2): AI Assistant opens with no title at 200% text (the area above the selector is blank until you scroll).
- AI model combo filters by the opened text instead of the edited text (combo_row.rs).
- Done in 0.18 (Phase 2): Account captions at 200% text can break into short word fragments; readable and inside the card, polish only.

## Later (0.18, group similar emails #120 follow-ups, 2026-12-16)

- Reader read marks: after an explicit unread, a collapse and a reopen within the same reading, a card that was auto-marked read before can stay unread (the `attempted` set in thread_web.rs survives when `kept_unread` is cleared); groups and ordinary conversations alike. Opening the conversation again restores normal marking.
- Reader text menu: a wheel scroll inside visible selected text drops the selection's keyboard menu (Copy); Shift+Right brings it back.
- Reader text (pre-existing): Shift+Right from an empty caret does not start a selection.
- CodeQL: main has open "hard-coded cryptographic value" alerts on the live Stalwart test logins (calendar_view.rs, contacts_view.rs) and demo fixtures, "cleartext logging" on device_sync/worker.rs, and "non-https URL" on reader.rs post_form; triage (fix or dismiss with a reason) so PRs stop showing them as new when lines move.

## Later (0.16.0 merges #83, #105, #107, 2026-12-16)

- Servo (#83 review): SMEM-25 a "no free context" error on Linux is kept as a permanent web error; SMEM-26 quarantined contexts that were shared for a moment stay quarantined (at most 8); SMEM-27 a parked main message loses Ctrl+C (layers.rs, webview.rs); SMEM-28 the macOS memory sampler returns 0.
- Servo on Linux: glibc keeps about 300 MiB of freed memory until trimmed; consider calling malloc_trim after views close.
- Servo: the system-font cache still grows slightly over many open/close rounds.
- Compose (#105): compact attachment cards can take the full width; the mockup puts two on a row.
- Toolkit (#107): on tiled Linux windows the 8 px inner resize band can still take a press meant for an edge scrollbar; mdmail sets no no-resize areas.

## Later (white boxes review #104, 2026-12-16)

- Settings: opening a folder's ⋯ menu can briefly hide wrapped descriptions further down the page, outside the menu (choice dropdowns are fixed).
- Filters: a long If/Then summary is cut off on one line; the tooltip has the full text. Could wrap to two lines.

## Later (0.16.0 reviews, 2026-12-14)

- **Stopping Servo at quit (#101 review):** if Servo takes longer than 3 s to stop, mdmail still exits through the library's C++ destructors, so the old Linux crash could return (`src/ui/mod.rs:175`); the last `join()` has no time limit (`src/ui/webview/servo.rs:1123`); `stop()` hides a panic during teardown (`engines/servo/src/lib.rs:30`); the twenty-card engine test does not call `stop`, and the child-process test has no deadline.
- **macOS Cmd+Q skips the normal quit (#101 review):** the system menu's Quit calls `terminate:` directly, past mdmail's own quit steps. Check whether a draft, a settings change or a queued write can be lost, and route it through the normal quit.
- **Servo reader (#73 review r2):** the 15 s start-up timeout can switch Servo off for the session if a slow shell becomes ready just after it fires (`src/ui/webview/win_servo.rs:221`); the status probe can still say "starting" after the view failed (`src/ui/webview/servo.rs:154`); the teardown test may drop the view before its first load (`engines/servo/tests/engine.rs:187`); the bench times the first message after `open` returns, leaving out Servo's start-up, and labels runs by the requested engine (`tools/servo-desktop-check.py:843`, `:845`). Drag-select copy fails in the desktop check on both engines.
- **Narrow reader (#76 review r4):** reopening a kept conversation can apply a stale read mark to a card from another folder (`src/ui/window.rs:2748`); the reopen test stops before timer scheduling and receipt dispatch.

## Later (0.19.1 reviews, 2026-12-20)

Low or unlikely findings from the Neon and Opus reviews of #157 and #158 that did not block a merge.

- **Tables from Excel (#157):** a one-row or one-column table copied inside mdmail pastes back as lines; one
  row from Google Sheets pastes as lines; a partial table row copied in Firefox becomes a table; a range of two
  rows and two columns or more with one filled cell stays a mostly empty table; an all-empty Excel range pastes
  a picture. No test for one filled cell of many, or for reopening a one-row draft.
- **Servo scrollbars (#158):** a box inside a message that scrolls by itself (`overflow:auto`) shows no bar,
  and can move by up to 12 px when the page is fitted again; holding the button on the track moves one page
  only; the wheel in a conversation on a scaled display uses device pixels; a message opened after one with a
  shorter header can show its bar about 150 ms late and wrap again; a wide message's card cut by the pane's
  edge is laid out a few times more per scroll step (`hbFit`, `src/mailview.rs`). The wait timer and the
  diagonal wheel have no tests of their own.
- **Servo pointer (#158):** a button held while the view is loaded again or the engine is switched stays in
  `View::down` until its next press (`src/ui/webview/servo.rs`); in a view about 60 px wide a release outside
  can count as a click.

## Upstream fixes that apply to mdmail (Bulwark 1.23 and 1.24, Stalwart 1.3, checked 2026-12-20)

Found by reading the code at `ef3de76b`, nothing run. "Read twice" = checked a second time. The numbers are
Bulwark's issues. Most serious first.

- **Meeting in someone else's shared calendar (#2158, read twice, M):** the organizer is always the signed-in
  address (`me[0]`, `src/cal_editor.rs:138`; saved at `run_save`, `src/ui/window/calendar_view.rs:410`), so
  guests may get no invitation. That Stalwart sends only for the calendar owner's address is Bulwark's word:
  try it on 1.3.1 first, with the login and then the owner as organizer.
- **Emptied list (#2036, read twice, S):** select all loaded rows of a long folder and delete or move them: the
  list shows empty though older mail is left, until the folder is opened again. `near_end()`
  (`src/ui/list.rs:485`) is false without rows; the exception (`src/ui/window.rs:2209`) is for the demo only.
- **Replies in a shared mailbox (#2194, M):** the mailbox's own address does not count as ours
  (`src/compose.rs:1177`, `:712`, `:1236`), so a reply to mail we sent can go to the mailbox itself. A reply to a
  shared account's message never marks it answered (`src/ui/window/composing.rs:805`, on purpose today).
- **Move rules and the spam guard (#2076, read twice, S):** "Always move from sender" skips mail that scored as
  spam but reached the Inbox because the sender is a contact (`src/quick_rules.rs:104`). "Include spam" in
  Filters is the way round.
- **Unsubscribe (#2211, read twice, S):** where mail and one click are offered and DKIM does not vouch for the
  sender, the one-click address opens in the browser, where it often fails; use the mail (`src/reader.rs:909`).
- **Task notes written as HTML (Stalwart 1.3.0, read twice, S):** tasks from Outlook would show raw tags, and a
  save leaves `descriptionContentType` as it was (`src/cal_extra.rs:503`, `:759`).
- **Contact search (#2070, read twice, S):** names and email addresses only, not company, department, title or
  address (`src/contacts.rs:158`).
- **Trusted senders (#2108, S):** their cards fill All contacts and can show in Duplicates (`src/contacts.rs:375`).
- **Signature length (#2032, S):** over 2047 bytes is refused here; Stalwart has taken 100 KB since 1.2.2
  (`src/identities.rs:22`; M3 in `docs/bulwark-1.22.2/stalwart-1.2.4-check.md`).
- **Rare or cosmetic (S):** two of our addresses invited and the other one answered still asks (#1793,
  `src/calendar.rs:1202`); "Automatic reply" looks on after its end date (#2219,
  `src/ui/settings_page/vacation.rs:54`).
- **To try:** an `.ics` time ending in `Z` on Stalwart 1.3.1 (`recurrence.rs:33` drops a `Z` left in `start`); a
  mail in a `position:absolute;top:0;bottom:0` box inside a conversation may be cut off (#2197,
  `src/mailview.rs:220`).
- **Bulwark 1.24 plugin sections (found in the review of #162, S):** a filter save in mdmail drops a `require`
  above the metadata and the section's `# END` line, so Bulwark no longer knows the section and the server may
  refuse the script (`parse`, `external_blocks`, `src/sieve.rs`). Traced on our side only.
- **Small leftovers from the Neon review of #162 (traced only, S each):** `skip_if` (`src/sieve.rs`) does not skip
  a `text:` string in an `if` test, so a hand-written rule with a brace inside one is cut in two on a save
  (Bulwark 1.24 has the same); `vacation_include_of` reads an `include` line inside the auto-reply's own text
  where no include block comes first; `post()` in `tools/upstream_watch.py` can cut a long issue inside a code
  block, which then shows the hidden marker.
- **Ideas from the same releases, picked by the owner (2026-12-20):** "Did you mean gmail.com?" for a misspelt
  mail domain; "You replied on ..." above an answered message; drag a message out as `.eml` (may need `winit`
  0.31, see `docs/CRATES-PLAN.md`); a reply marks the conversation's earlier unread mail read.
- **Calendar ideas, for later with the other Bulwark items (owner, 2026-12-20):** show and edit event categories;
  a mark on private events; "this event is in the past, guests are not notified"; new task from a right-click on
  a day. The 68 others are in [docs/MISSING-FEATURES-2026-12.md](docs/MISSING-FEATURES-2026-12.md).

## Later (0.19.0 reviews, 2026-12-19)

Low or unlikely findings from the Neon and Opus reviews of #139–#154 that did not block a merge. Later
rounds changed nearby code, so recheck before fixing.

- **Flaky tests:** `the_shell_runs_in_servo` ("a drag selects the text", `src/ui/webview/servo.rs:2374`)
  fails now and then on hosted macOS and Linux; `switching_between_cached_messages_never_draws_an_empty_body`
  and `a_waiting_open_never_opens_unwanted_or_half_made` fail now and then on Windows.
- **CI:** the shared local CI queue can hand one worktree another's results when two sessions submit the
  identical command; add a unique flag (such as `--no-fail-fast`) until the launcher keys jobs by worktree.
- **vCard:** the app's vCard import and export drop custom `X-` properties (`src/vcard.rs`). A partial
  birthday is lost on edit (#140).
- **Reader (#139, #140):** Space on the quoted-text button scrolls the page in conversation mode (the shell's
  key handler should leave SUMMARY/BUTTON alone); the quote-fold CSS is on every page (harmless). Files-area
  HTML risky-link text; F6/Delete guard over the preview; CSV "0 rows" note.
- **Composer tables (#143):** in the text editor a table with merged cells now sends filler cells; `pad_tables`
  builds rows × columns with colspan up to 64; a caption or ragged row can make `pad_tables` skip a grid. In
  the plain text editor a reopened draft's HTML signature never swaps on a From change (predates #143).
- **Colour emoji (#146):** a COLRv1 glyph with a huge transform may make vello flatten slowly (unverified);
  colour fonts add glyph cache entries per text colour and alpha; emoji above about 445 px fall back to one
  colour.
- **AI reminders and tasks (#145):** all-day events with default reminders; clearing a due date on a startless
  series; a date-only start shown as a date; a preset email reminder becomes a display one after re-adding a
  due date in the task editor; kept dateless reminders are hidden in the editor; a whitespace-only place on the
  card. Clearing a task's due date keeps its fixed-time and email reminders, unlike the task editor (owner to
  confirm).
- **AI writing (#147):** closing an untouched agent revision drops its proposed changes (by design); an edited
  revision recovered after a crash comes back as a copy; `html_draft` treats an untyped HTML part as plain; a
  reply draft reopened by the agent loses its "answering" link; `open_compose` checks a parked draft before the
  active login.
- **AI organising and accounts (#148, #149):** trusting a sender through the local fallback skips the refresh;
  the forged-sender text is misleading when the window is unreachable; no window tests for the refresh and
  account line; `save_message_as_template` accepts a spoofed own From; `folder_subscribed` ignores the account;
  signature notes miss case and protocol-relative URLs; an identity deleted between rebuild and send; the
  filter id is trimmed on one side only.
- **AI contacts (#152):** an ADR label is hidden when the address has parts on the vCard export path; the
  import card discloses a photo without showing it; U+2028 inside a note shows raw on the create and update
  cards; a non-base64 media `data:` value over 10,000 characters refuses the import; the "and N more left out"
  line is not counted toward the card size.
- **AI calendar (#154):** the agent can't change "this and following" occurrences; it points to the event
  editor.

## Later (0.16.0 review, 2026-12-14)

- **Meeting card accessibility (#79, MC-5):** Expose AccessKit screen-reader nodes (name, role, activation) for the meeting card's new action, RSVP, and footer controls.

## Later (0.15.0 fixloop, deferred as unlikely, 2026-12-14)

Findings from the round 1 fixloop reviews of #64–#70 that the owner deferred: unlikely Highs and Mediums, and
Lows. Each names the review round it came from; later rounds changed nearby code, so recheck before fixing.

- **Mail search (#64):**
  - PR64-59 (High impact, unlikely): Mark all as read checks each account's folders in turn. If an earlier
    account's folder role changes after its final check while a later account is still being checked, a
    confirmed message that has just left the folder can still be marked. Code inspection only
    (`src/mail_scope.rs:497-548`, `src/jmap.rs:1223`).
  - PR64-8, PR64-11 (demo only): after a whole-view mark, the demo badge and Unified Unread disagree; `in:trash`
    in All mail turns one Trash message into a 15-message conversation (`src/ui/demo.rs`).
- **Calendar and Tasks (#66):**
  - PR66-4: switching an existing "every 3 days" draft to weeks shows no weekday selected, but Done saves
    "Every 3 weeks on Thu." (`src/ui/repeat_dialog.rs:136`, `:178`, `:370`).
  - PR66-10: clearing Mail's search and switching to Calendar within 300 ms brings the search back on return
    (`src/ui/window.rs`, `src/ui/timers.rs:151`).
  - PR66-11: at 620 × 360 the More menu draws Refresh and Go to today below the window (`src/ui/calendar_page.rs:2295`).
  - PR66-6, PR66-13, PR66-17 (Low): a hover card keeps its old place after a resize; an open More menu isn't
    rebuilt when a resize hides the view tabs; a click outside the Due picker onto the trash button also opens
    Delete (`src/ui/task_panel.rs:364-402`).
- **Compose (#67, #69):**
  - PR69-29: with two parked drafts whose uploads failed, Quit's Discard… and "Discard this draft?" don't name
    the draft they delete.
  - PR67-9: after undoing a template, typing and deleting new text, Ctrl+Y brings the old template back
    (`src/ui/composer.rs:834-856`).
  - PR67-10 (source only): when another install reschedules the same message, this one drops or keeps polling
    its filing plan (`src/schedule.rs:122-170`, `src/jmap.rs:3111`).
  - PR67-17: at 520 × 480 with many To chips, the "Not a valid address" note for a Bcc chip is cut off
    (`src/ui/composer.rs:3212`, `:3386`, `:3432`).
  - PR67-25 (Low): a long send warning can be approved after jumping to its end without the middle having shown.
  - PR67-28: a forward with two HTML sections whose images share one Content-ID sends both images as ordinary
    files.
  - PR69-11 (Low): two full-address bubbles on same-named chips can overlap.
  - Low: the "Draft saved" notification briefly covers a file name in the attachment tray
    (`src/ui/window/toasts.rs:249`).
- **Contacts and Files (#68):**
  - PR68-7 (High impact, unlikely, code trace only): a contact update that arrives while the merge confirmation
    is open can pass the final check although it changed what the user saw (`src/ui/window/contacts_view.rs`).
  - Low: a related contact linked by UID shows as "(contact)" in place of the name (`src/contacts_x.rs:650`).
- **Settings (#70):**
  - Low: at 200% in a narrow column the filter's "is greater than" caption is clipped (`src/rule_settings.rs:479`);
    at 820 px and 150% the Delete action and Archive dropdowns cover the ends of their captions
    (`src/ui/settings_page.rs:96`).

## Later (settings redesign round 2 reviews, 2026-12-13)

Low and pre-existing findings from the ChatGPT Pro reviews of #58–#63 and z.ai's combined review of
#59–#63, checked against the code (the #61 preview item by reading the review only). None blocked a
merge.

- **Settings polish (#58):**
  - On the AI Assistant page, which storage place counts as the page's usual one, and so which rows
    get a note, can change (review: "AI search changing the majority"; `Scopes::common`,
    `src/ui/settings_page/catalog.rs:418-427`).
  - No page-wide note says where a page's settings are stored; the owner chose notes only on rows
    stored somewhere other than the rest of their page.
  - The keyboard can't scroll past read-only rows at the end of a page.
  - Readiness of AI connections when synced keys are locked on this device uses a fallback (review:
    "locked-key readiness fallback"; `src/ui/settings_page.rs:1321-1325`).
  - In a narrow window, the Filters editor's labels are squeezed behind the fixed-width toolkit
    fields ("Fiel", "Con", "Acti").
- **Filters drag (#59):**
  - A drag can reorder against a rule list the cache refreshed during the drag.
  - The first animated frame doesn't mark its whole damage area.
  - An imported multi-value numeric Size condition loses its threshold in the If/Then summary
    (`src/ui/settings_page/filters_x.rs:68-75, 267-279`).
  - A rule list reload that arrives while a dropped filter is still saving clears the drop preview,
    so the list snaps back until the save answers (z.ai; `filters.rs:191-197`,
    `settings_page.rs:1177-1186`).
- **Folders & tags (#60):**
  - No test for a folder role changing while its confirmation is open, and no visual regression
    tests.
  - A half-typed folder or tag name in the inline editors is dropped when Settings closes or the
    account changes. The old page kept the New folder name in the server cache; neither page asked
    (z.ai rated it Medium).
  - In search results, Move and New subfolder rows are added for every folder.
- **Out of office (#61):** the reply preview shows the last saved text while the message editor is
  open, until Done (z.ai; `vacation.rs:236-241, 404-405`).
- **Contacts (#62):**
  - A failed category rename closes the editor and drops the typed name.
  - If the session changes while a Contacts write is in flight, "Saving…" stays until the page
    reloads (`settings_view.rs`, the write's completion runs only while live).
- **Calendar (#63):** choosing Custom colour without a valid hex saves the previous palette colour
  instead of refusing.
- **Calendar (#63, pre-existing):** deleting a calendar another client has just made the default
  uses the cached `delete_prompt` check (`src/server_settings.rs:1718-1737`), with no fresh read
  before the destroy.
- **Tests:** `avatars::tests::gravatar_on_asks_for_the_photo_once_and_falls_back_to_initials` fails
  when the suite runs one test at a time and passes in a normal run; the cause isn't traced yet.

- **Wide pages (PR #131 review):** an earlier expanded conversation card does not use the wide flag, so its page stays in the text column (28 px narrower than the open card's wide slot) and is contained. A width-only change with no height change may not report wide (`mailview.rs` `m()` posts only when the height changed). There is no defensive clamp for a reader narrower than about 150 px.

## Later (0.14.0 release review, 2026-12-13)

Whole-release reviews by z.ai and GPT Sol of `v0.13.0...main`, checked against the code. The owner
released 0.14.0 as is and chose to fix these later. The five "fix first" items are fixed: the
`settings rows` diagnostic and own-client search in #56, the second account on a sign-in method
switch, All mail sync refresh and the 0.14.0 changelog wording in #57.

Rare or pre-existing, recorded only:

- **Concurrent list reloads land in any order** (#57 review, pre-existing). `reload_landed` checks
  generation and removals but not request order (`src/mail.rs:2005-2009`), so an older reload
  answering last can replace newer rows. #57 adds one more trigger (settings arriving by sync).
- **A duplicate account made by 0.14.0 stays** (#57 review). A repair keeps the selected row and
  doesn't merge an already saved row of the new sign-in kind (`src/login_store.rs:617-619`). Only
  after hitting the 0.14.0 bug; remove the extra entry by hand.
- **No live, UI or two-device test** for the sign-in repair and the sync refresh (#57).
- **Trust in the unified mailbox uses the active account (Sol: High; owner's own accounts).**
  `allow_remote` and "Always from this sender" read the active session's book, not the message's
  account (`src/main.rs:592-610`, `src/trustbook.rs:403-407`, `src/ui/window/reading.rs:1261-1271`).
  Turning book sync off copies the book into the device-wide list, whose account tags are ignored
  on lookup (`src/trustbook.rs:793-805`). The device list was already device-wide before 0.14.0.
- **Trusted-senders switch race.** Off can copy the book before an in-flight On migration has filed
  and removed local entries; those senders end up only in the book, which Off doesn't read
  (`src/trustbook.rs:520-550, 793-805`).
- **MCP blocks and 0.13.0 peers.** 0.14.0 drops `mcp/` on decode, so a 0.13.0 peer that edits one
  entry later can rebuild `mcp.json` from a partial map. No impact: the owner has no `mcp.json`.
- **Mixed-version "Tell accounts apart" and All mail.** Between 0.13.0 and 0.14.0 devices, the marker
  value can revert (0.13.0 rejects the other build's type), and an old Inbox push omits the new All
  mail keys. Ends when every device runs 0.14.0.
- **Save with both forwarding and a filter draft dirty.** Forwarding is written first, the filter
  job then sees a changed Sieve state and refuses; the filter text stays in the draft
  (`src/server_settings.rs:2005-2027, 808-823`).
- **Refresh with a rotated client secret.** Saved-token adoption compares endpoint and client id,
  not the bound secret (`src/oauth.rs:790-820`); a running instance can pair a new refresh token
  with a stale secret after a same-id secret change.
- **Provider error text in sign-in errors.** Browser callback and token errors include the
  provider's `error_description` verbatim (`src/oauth.rs:336-338, 590-596`).
- **Hand-written Sieve blocks move on a structured save** (pre-existing): external blocks are
  rendered after managed rules (`src/sieve.rs:119-149, 781-789`).
- **"Not run on this message" on older AI report formats.** Absence of a parsed verdict is shown as
  not run, though an older trusted format may carry evidence (`src/ui/window/reading.rs:43-47`,
  `src/ui/reader_pane.rs:179-185`).
- **Weak or missing tests.** The trustbook wiring test is source-text only. The drag test runs in
  demo mode. The structured OAuth test calls helpers
  directly. #52's landing test asserts a synthesised heading. No test yet for:
  - 0.13.0 `desktop.*`/DND/calendar-view/protocol records being preserved;
  - the MCP re-add by a 0.13.0 peer;
  - the switch upgrade with Mail previously synced;
  - `restore::connect` with `passwordCode`/`clientSecret`;
  - two accounts with different trust books.

## Later (0.13.0 release review, 2026-12-12)

- Reader Show details link has no accessibility-tree node (name, expanded state, activation); PR #45 review, deferred with the a11y stage.
- **Quit Anyway skips learning (#43 review, Low):** a send still held for Undo is queued for
  learning, but Quit Anyway exits without `drain_learning` (by design since #42's third review), so
  that message may not be learned. Learned-phrase data only; mail is unaffected.
- **Before relying on 0.13.0:** a real Hub → Inno Setup quit smoke test, and a look at the calendar
  preview and side editor on screen; neither was done before release.

## Later (review follow-ups from the 0.12 todo PRs, 2026-12-11)

Low items from the GLM-5.4, GPT Pro and Fable reviews; none blocked a merge.

- **Copy to (#26):** none left.
- **Not spam (#27):** none left.
- **AI with long mail (#28):** none left.
- **Task menu (#29)** (done in 0.13.0). The circle's right-click menu shows the Due date arrow
  and checks current write permission when an action is selected.
- **New mail scroll (#30):** `contacts_view.rs` compose and other direct `view = RailItem::Mail`
  paths skip `mail_page_returned`; returning to Mail during a pending push or sync is untested.
- **Reply spacing (#31):** the draft round-trip test now ignores every empty paragraph, not only
  the added one; the plain-text composer loses its "Write your message" placeholder on a reply; a
  reply sent without typing starts with two blank lines; a reply reopened from Drafts loses the gap.
- Done in 0.13.0: **AI chat across pages (#32).** A settings sync that closes the assistant
  releases its focus, the unconfigured reset test uses explicit settings, and the draft refusal
  explains what to do when a composer is already open in Mail.
- **Markdown in Files (#34):** dead `#anchor` and relative links still show a hand cursor; a link
  opens on release even if the press started elsewhere; absolute local image paths are read from
  disk; the page is parsed and first laid out on the UI thread (one very large block can stall
  briefly); the scroll position jumps when the width changes; syntect grows the binary.
- **Image Details in Files (PR68-R5-5).** At 520 × 480, a very long wrapped filename can push
  the end of the path below the visible pane. Details needs its own scroll area when its content
  overflows, independent of image zoom and gallery navigation.
- **Contact photo merge (PR68-R7-10).** A blob-only photo and a URI-only photo may both remain
  when a third card identifies the same resource by both. Consolidating the three representations
  requires reconciling all compatible entries and their references.
- **Spam header provenance (#35):** an SMTP hostname under a different registered domain from the
  JMAP URL needs a way to identify it as the account's server. Supplemental SMTP checks without
  the expected trusted trace and end marker need independent server provenance.

## Archived and deferred

- **Mail search review** (PR #64 round 4). PR64-25 tracks merging unqualified cross-account demo hits. PR64-26 tracks demo recipient, body and size predicates. PR64-27 tracks keeping the demo fixture's role inventory in sync with settings changes. PR64-28 tracks demo and live `is:anything` scope differences in unified views. PR64-29 tracks switching the inclusive Before date to the exclusive start of the next local day.
- **Mail demo review** (PR #64 round 5). PR64-37 tracks re-evaluating an open No tags search and its action after a tag edit. PR64-38 tracks duplicate demo hits in expanded All mail confirmations. PR64-39 tracks showing unresolved tag errors in unified demo views.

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
