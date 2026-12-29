# Known gaps

What is wrong or unfinished in mdmail today. Only open items are listed: when one is done, delete it here
and say so in [CHANGELOG.md](CHANGELOG.md).

- Features still to build, and the owner's decisions: [ROADMAP.md](ROADMAP.md).
- Low or unlikely findings from past reviews, by area: [docs/REVIEW-FINDINGS.md](docs/REVIEW-FINDINGS.md).
- Parity with Bulwark, row by row: [spec/parity.csv](spec/parity.csv). `python tools/parity-check.py`
  checks the file and prints the counts.

Last checked against the code on 2026-12-29 (0.23.0).

## Reader

- **A big pasted Excel table is very slow in Servo.** The owner has a real message: 2.9 MB of HTML, one table
  with 138 rows and about 6,700 cells, an inline `style` on nearly every cell, no pictures. Find where the time
  goes (style matching, table layout, `src/email_dark.js`, or the fitting and height passes in
  `src/mailview.rs`, `hbFit`) and compare with WebView2 on the same message.
- **Header and page do not always change in the same frame** when switching messages. The owner wants no partial
  frame. What is left:
  - WebView2 composes its page separately, so about one frame shows the old header over the new page. A snapshot
    or a composition transition would be the real fix. `tools/flicker/switch_speed.py` measures it.
  - Servo on Linux and macOS does not hold its frames back until the header is drawn (Windows does).
  - Between a full-width page and a narrow one, one to three partial frames show in both engines.
  - Conversations are neither kept ready nor waited for.
  - Delete, Reply, Archive and the like on a message whose page is still being made open it half made.
- **Tray and window on Linux.** Opening a windowed mdmail from the tray draws its shadow margin as an opaque
  black band. On X11 the focus request at that moment is dropped, because the window is mapped later. Both are
  probably fixes in the toolkit. Check whether `MD_SHADOW=none` avoids the band.
- **Quitting while maximised on Linux or macOS loses the normal window size.** The toolkit's `window_state::capture`
  knows no normal rectangle there and saves the maximised one. Needs a fix in the toolkit.
- **macOS: the previous message can show for a moment** before the next one. Reported on 0.8; not checked again
  since the switching work in 0.18.

## Mail, filters and sending

- **A comment between `else` and its brace is misread** when it holds `{` or `}` (`skip_if_chain` in
  `src/sieve.rs`). The next save of such a hand-written filter can write a broken script. Skip white space and
  comments first, then require the brace.
- **Forwarding mail that came from one of your own addresses** goes out from that address. Reply no longer does.
- **Notifications come only from the active sign-in.** Other signed-in accounts update their counts silently.
- **macOS: Cmd+Q** ends mdmail through the system, past its own quit steps (#101). Check whether a draft or a queued change can be lost.
- **Trusted senders:** the people you reply to are not trusted on sending, and a session that is not remembered
  does not copy this computer's list into the address book.
- **Server rules and mdmail's filters:** a write to Stalwart's own `managed` script (its web rules, junk lists,
  Out of office) switches mdmail's script off unless that script includes it. mdmail keeps an include that is
  there and adds one when Out of office needs it (`src/vacation.rs`). Check on a live server that rules made
  elsewhere cannot switch the filters off.

## Calendar and files

- **Replies without a `METHOD`** in the calendar part are not recognised as replies.
- **Stored participant data:** the compatibility copy `_roles` can end up in the journal of a split series.
- **Names with decomposed accents** (as macOS writes them) are matched when uploading, but not yet in Files
  search, in new text files or in the assistant's file tools.
- **Move Undo in Files, the folder order and the calendar** writes the old state back without checking that
  nothing changed in between.

## Settings

- **No way to clear a bad saved sign-in client while signed out.** Until then: leave the user name blank, sign in
  through the browser, and clear the client in Password & sign-in.
- **"Use defaults" for All mail folders** does not travel through Inbox settings sync. The next push from another
  device brings the old selection back.
- **Two settings are read but have no row:** `birthdayCalendarColor` and `calendarNarrowWeekAllDays`.

## Built but not connected

- **Crash guard and safe mode** (`src/crashguard.rs`). Nothing starts it; only the sender pictures ask whether safe
  mode is on. Connect it or delete it.
- **A second store for the window's place** (`src/winstate.rs`). Nothing calls it; the toolkit's is used. Delete it once the
  toolkit remembers the normal size on every system.

## Assistant

- **Claude on macOS and Linux copies the whole Claude program on every turn** into the conversation's temporary folder
  (`launch_file` in `src/assistant/claude.rs`). With `/tmp` in memory each copy takes RAM, and a `/tmp` that forbids
  running programs stops it from working.

## Updates

- **Update information is not signed.** `hub.txt` and `mdmail-update*.txt` come from the same GitHub release as the files
  whose checksums they hold, so whoever can change a release can change both.
- **macOS and Linux check only the first address** (`src/updater/desktop.rs`). Redirects stay on HTTPS and the checksum is
  still compared, but Windows also refuses other hosts (`src/updater.rs`).

## Accessibility (paused by the owner)

- The message page is not in the window's accessibility tree when it is drawn as a layer, so a screen reader
  switches the reader to the windowed page ([docs/webview-seams.md](docs/webview-seams.md), S9).
- Show details and the meeting card's buttons have no nodes. Selection in high contrast needs a toolkit option.
- Shift+F10 on a filter or calendar card that is scrolled out of view opens its menu off screen.

## Dependencies

- **RUSTSEC-2026-0724 (`zbus`).** `keyring` 3.6.3 still brings `zbus` 4.4 on Linux; a program on the same D-Bus can
  cut mdmail off from the bus. It needs a newer `keyring` or `keyring-core`. The lockfile holds three versions
  of `zbus`.
- `spec/upstream.toml` still records Stalwart 1.3.1 and Bulwark 1.24.0. mdmail 0.23.0 was tested with Stalwart
  1.3.1 and 1.4.0 and with filters from Bulwark 1.26.3.

## Tests and CI

- **The packaged macOS app stops answering in the launch test** (`tools/desktop-smoke.py`, run by CI on `main` only).
  It failed twice on `c67ecfa6` in `check_web_reader`; the cause is unknown. The last pass used Rust 1.100.1, both
  failures 1.101.0. Old code on 1.101.0 and new code on 1.100.1 each passed 3 of 3; new code on 1.101.0 got no Mac
  runner. Run that one and CI's exact steps, with a stack sample at the timeout. The release workflow does not
  run this test.
- **Tests that fail by chance.** Re-run the failed job on the same commit or tag, and note it here:
  - `the_shell_runs_in_servo`, "a drag selects the text", on macOS and Linux;
  - `profile_private_memory_lifecycle` on Windows (once 111.5 MiB against a limit of 107.9; if it fails again,
    look for a leak);
  - `switching_between_cached_messages_never_draws_an_empty_body` and
    `a_waiting_open_never_opens_unwanted_or_half_made` on Windows.
- `avatars::tests::gravatar_on_asks_for_the_photo_once_and_falls_back_to_initials` fails when the suite runs one
  test at a time. Not traced yet.
- **`tools/privacy-check.sh` always fails** on a made-up web address in a test in `src/vcard.rs` (the directory
  entry on `dir.example.com`), which it takes for a home folder. With the pre-push hook on, every push would stop. Change the
  test's address or the rule for `/users/`.
- No workflow runs `tools/test_upstream_watch.py`.

## Not tried by hand yet

- Composition with a real Windows IME: candidate window, inline text and caret [G-091].
- Real copies from Excel with a hidden column, and how Outlook shows our cell widths.
- Sender pictures and brand certificates over a long session with a live account.
- The checks on real macOS and Linux desktops listed in [docs/PORTING.md](docs/PORTING.md).
