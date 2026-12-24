# TASK: the mdmail backlog after 0.21.0 (cloud session, 2026-12-24)

You work alone and nobody answers questions while you work. When something is unclear, decide, and write the
decision and its reason in the pull request's text.

## Goal

One **draft** pull request from this branch to `main`, with CI green on its newest commit. It holds as many of
the items below as you can finish, **in the order given**. A finished item is worth more than three half-done
ones. Push after every finished item.

Each item gets its own commits, with messages starting with the item's id (for example `C3: ...`). Every commit
must build, and the tests must pass at the end of each item, so that the owner can take items one by one
(cherry-pick) or drop one by reverting its commits.

## How this repository works

- **What it is:** mdmail is a Rust desktop mail, calendar and contacts client for Windows, macOS and Linux, for a
  person's own Stalwart (JMAP) accounts. Read `CLAUDE.md`, then `docs/CRATES-PLAN.md` and `GAPS.md`. The interface
  is the project's own toolkit, the git dependency `markdown-shared-rs`, pinned in `Cargo.toml`. **Leave the pin
  alone.**
- **Linux packages** (as in `.github/workflows/ci.yml`):
  `sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libxkbcommon-dev libfontconfig1-dev libfreetype-dev libssl-dev pkg-config clang hunspell libx11-dev libx11-xcb-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxcursor-dev libxrandr-dev libxi-dev libxkbcommon-x11-dev libwayland-dev libdbus-1-dev libxdo-dev libayatana-appindicator3-dev xvfb xauth`
- **Build and test:** `cargo check --locked --all-targets`, then `cargo test --locked` (about 4,400 tests). For one
  test: `cargo test --locked <name>`. If the lockfile has to change (new crates), run `cargo update -p <crate>` or
  a plain `cargo build` once, then go back to `--locked`.
- **Do not build the Servo engine** (`engines/servo/`, its own workspace). It is very large, and CI builds it:
  `.github/workflows/servo-engine.yml` runs on every pull request that touches `src/**`, `Cargo.toml` or
  `Cargo.lock`, on Windows, Linux and macOS, and takes 70 to 90 minutes.
- **If this machine is too small or too slow** to build or test: push, and let CI do it. On a pull request,
  `ci.yml` tests Windows (pinned nightly) and Ubuntu 26.04, and `advisories.yml` checks both lockfiles when one
  changes. CI covers what this machine can't: Windows-only code (`cfg(windows)`, WebView2, `clipboard-win`,
  `winmail.dat` reading paths) is compiled and tested only there.
- **Generated, never edited by hand:** `ui/settings-schema.json`, `Cargo.lock` (only through cargo), and the
  patched crates under `engines/servo/patched/`.
- **Workflows you must not start, and must not change:** `release.yml` (it publishes a release),
  `servo-engine-build.yml` (it stores the engine library that releases use), and `upstream.yml` (it writes GitHub
  issues). Don't change `tools/write-hub-txt.ps1` or `packaging/inno/` either. A pull request starts `ci.yml`,
  `servo-engine.yml` and `advisories.yml` by itself; that is all you need.
- **Changelog:** for each user-facing change, add a line under a `## Unreleased` section at the top of
  `CHANGELOG.md` (create it above `## 0.21.0`), in the style of the lines below it: plain words, saying what the
  user notices. Don't touch the version in `Cargo.toml`.
- **Status files:** when an item closes a `GAPS.md` entry or a `docs/CRATES-PLAN.md` row, update that entry
  (mark it done with the pull request, or remove what is now fixed), in the file's own style. Keep the files'
  CRLF line endings.

## Rules

- **Check every item against the code first.** Places and causes below come from reviews and surveys; some were
  only read in the code, never run ("traced only", marked *guess*). If an item is wrong or already fixed, don't
  change anything for it: say so in the pull request, with proof (a test, or the lines that show it).
- **Tests:** every fix gets a test that fails without the fix. Write it first and see it fail. Never weaken,
  skip, `#[ignore]` or retry a test to get it green, and never re-run CI to make a failure go away. When CI fails
  in a test your change didn't touch, prove it is not yours (the same failure on `main`, or in a run of
  `main` linked from the run list) before you call it unrelated.
- **Known unreliable tests** (fail now and then on hosted runners, also on `main`):
  `ui::webview::servo::tests::the_shell_runs_in_servo` (macOS and Linux, "a drag selects the text");
  `switching_between_cached_messages_never_draws_an_empty_body` and
  `a_waiting_open_never_opens_unwanted_or_half_made` (Windows). If one of these fails on your commit, look at the
  log: when it is the known failure, push your next commit and see whether it passes there. Say in the pull
  request where it failed. Item F1 works on the first one.
- **Licence:** mdmail is AGPL-3.0-only for now, but the owner may later remove what came from Bulwark Webmail and
  choose another licence. So **copy no code and no text from Bulwark** (https://github.com/bulwarkmail/webmail)
  or any other project. You may read Bulwark to see how something behaves, then write your own code. Every new
  crate must be MIT, Apache-2.0, BSD, ISC, Zlib, Unicode or MPL-2.0 licensed, and must pass
  `deny.toml`.
- **Security:** no secrets, tokens, passwords, mail text or addresses in logs or test output. Keep the existing
  link, image and sender checks; a change may never let remote content or a click through that is blocked today.
- **Don't change:** the version, the release workflow and tools, the toolkit pin, the Settings layout (rows,
  order, wording) except where an item says so, the sync wire format (`device_sync`: other devices still on
  0.21.0 must read what this writes), and anything stored on disk in a way an older version can't read.
- **The interface:** the owner looks at every visible change in the running app on Windows before merging. Follow
  the existing look: the same toolkit widgets, icons from the existing set, sizes and spacing like the nearest
  existing control. Every new control is reachable by keyboard and has a tooltip or label.
- **Other faults** you find on the way: don't fix them unless they are tiny and inside code you are changing
  anyway. List them in the pull request's text, with file, place and how you found them.

## Work, in this order

Places name a file and function. Line numbers are left out on purpose: the code moves.

### Part C: crate replacements (owner approved all ten on 2026-12-20; items 1 and 7 are done)

Read `docs/CRATES-PLAN.md` first: it has the reasons, and the table "Test inputs behind the run marks" holds
inputs that must become tests in this pull request. Check each crate's newest version, licence and RustSec
advisories on the day; if a planned crate turns out to be a bad choice, don't use it and say why.

- **C2: time zones with `jiff`.** `chrono-tz` is unmaintained, and its rules are from March 2025: Vancouver,
  Edmonton and Winnipeg dropped the clock change in 2026, so winter times there are an hour off. Use `jiff` for
  zone conversion only (the rest stays `chrono`; the plan says new code may use `jiff`). Windows has no system
  time zone database: make sure `jiff` bundles one there (`jiff-tzdb`), and check what it does on Linux and macOS
  (system database or bundled; with a system database, the tests must not depend on the runner's version for the
  2026 changes, so test those through the bundled one). Test: those three cities in January 2027 give -7, -6 and
  -5, and a few known older conversions are unchanged (Europe/Istanbul, America/New_York across both 2026 DST
  changes, a recurring event across a change). Remove `chrono-tz` when nothing uses it.
- **C3: domain list with `psl`.** `avatars::root_domain`, `body_menu::registrable_labels` and `auth::aligned`
  (also `auth::same_server`) use a short hand-made list. Use the full public suffix list. Tests: the plan's inputs
  (`mx.firm.com.pl` -> `firm.com.pl`, `www.x.bel.tr` -> `x.bel.tr`, `a.gov.vn` -> `a.gov.vn`;
  `same_server("evil.duckdns.org", "mail.me.duckdns.org")` is false), and the cases the existing tests have.
  Remove the hand-made list, including the part marked as taken from Bulwark's `avatar.tsx`.
- **C4: text decoding.** One entity decoder and one charset decoder for the places listed in the plan
  (`reader_text`, `html_text`, `import`, `html_to_text`, `quoted`). `mail-parser` is already a dependency; add
  `chardetng` for text files without a charset. `&uuml;` and its kind decode, `&#8217;` decodes in `html_to_text`,
  Turkish windows-1254 text files read right (also when the file names its charset, which is ignored today),
  `winmail.dat` attachment names too (*guess*: read in the code only). And: a `<head>` that is never closed before
  `<body>` empties the quote and the text view today; fix that in our code. Tests: the plan's table.
- **C5: search without accents, and file types.** `match_rank("sumeyye", ["Sümeyye"])` and
  `("istanbul", ["İstanbul"])` match (fold with `icu_normalizer`, already a dependency, plus a rule for dotless
  `ı`). `mime_for` gives the real type for .odt, .heic, .7z, .mov, .json and .md (`mime_guess`); .mp4 and .mp3
  stay right.
- **C6: upright photos.** Phone photos follow their EXIF rotation tag; nothing reads it today (*guess*: code
  only). The `image` crate is a dependency already. Make one shared decode function for the four places that
  decode pictures now, and test it with small JPEGs with orientation tags 1, 3, 6 and 8 (make them in the test).
- **C9: small duplicates.** Four URL percent-encoders become `percent-encoding` (in the tree already); `sha1`
  goes in favour of `ring` (already a dependency) where it is used. Seven file savers use `settings::write_text`
  (sync to disk, unique name, retries), the settings-sync and calendar journals first. Find the seven; the plan
  doesn't name them all. The output must stay byte for byte the same (test it).
- **C8: assistant Markdown with the toolkit's `mdshared-md-core`.** It is already a dependency at the pinned
  commit. Replace mdmail's second Markdown parser for the assistant (`src/assistant/markdown.rs` and
  its callers; about 1,150 lines) with it. Keep the `email` draft block and the link rules (what counts as a link, which links
  are refused). Every existing assistant Markdown test must still pass unchanged; add tests for the draft block
  and links if there are none.
- **C10: flaky tests with `cargo-nextest`, trial first.** It runs one process per test, which may be slower or
  break tests that share state. Try it on this machine and in CI (`ci.yml` pull request steps only; leave the
  `main` and release steps alone). Adopt it only if the suite stays as reliable, the wall time grows by no more
  than about 20%, and it retries **only** the three tests named under "Known unreliable tests", reporting each
  retry. Never retry layout tests. If the trial fails, keep `ci.yml` as it is and report the numbers.
- **C11: found on the way (no crate):** cap the size of one push event in `jmap::SseParser` (the assistant's
  reader stops at 16 MiB; pick a cap with a reason, and test that a bigger event is refused without unbounded
  memory), and remove the unused part of `src/rte/layout.rs` (prove it unused). Leave `crashguard.rs` alone: wiring
  it or deleting it is the owner's choice.

### Part D: the two failing Dependabot updates

- **D1: `rfd` 0.15 -> 0.18** (Dependabot #171 fails to build on Windows and Linux) and **D2: `zbus` 4 -> 6**
  (#174 fails on Linux; it is used in `src/secrets.rs` for the Secret Service). Make the code build and the tests
  pass with the new versions. The file dialogs and the saved passwords must keep working as before: for zbus, the
  same service, collection and attributes, so passwords saved by 0.21.0 are still found. Say in the pull request
  that the owner can close #171 and #174 after this.
- **D3: a fixed-answer test for the sync key** (`src/device_sync/crypto.rs`, `argon2`). Dependabot #172 moves
  `argon2` to 0.6. Add a test with a fixed password, salt and parameters, and the exact key 0.5.3 derives today.
  If a key changed, every other device could no longer read sync data. Don't update `argon2` yourself.

### Part E: owner todos with a decided behaviour

- **E1: light mode for one message, from the message.** See `GAPS.md` › "Owner todos (2026-12-21)". In the dark
  theme, a button in the reader, in the conversation view and in a message opened in its own window switches the
  open message between mdmail's dark conversion and its original light look. Decision (the owner was not asked;
  write that in the pull request): **it is not saved.** It resets when another message opens, as Outlook's
  "turn the lights on" does. With Settings › Reading › "Always show emails in light mode" (`emailAlwaysLightMode`,
  `page()` in `src/main.rs`) on, the same button shows the dark version instead. Hide the button in the light
  theme, and for plain-text mail if dark conversion doesn't apply to it. It must work with the default engine
  (WebView2 on Windows, WebKitGTK on Linux, WKWebView on macOS) and with the opt-in Servo engine. Test the state
  logic and the HTML or CSS each state produces. Keep the setting where it is.
- **E2: Excel tables, merged cells and Clear formatting.** See `GAPS.md` › "Owner todos (2026-12-20)". Merged
  cells that really span: today the places a merge covers get no look, so Excel's "Merge & Center" title row shows
  one coloured cell and then blank ones with mdmail's own frame. And Clear formatting leaves a cell's look; it
  should remove it (plain text in a dark cell reads well in the dark editor but is sent black on dark). Build the
  tests from Excel's HTML clipboard format (`Version:0.9 StartHTML...`, `<td colspan>`, `x:str`, `class=xl65` with
  a `<style>` block); the composer's existing Excel tests show the shape. The hidden-column and Outlook-width cases
  in that entry need real Excel and Outlook: leave them.
- **E3: avatars.** Same `GAPS.md` entry: records changed in the last 3 seconds before quitting are not saved; add a
  final save on close. A brand logo's certificate end is kept as an `Instant`, which doesn't advance while Linux is
  suspended: store a `SystemTime` (if it is stored on disk, an older file must still load).

### Part M: mail ideas the owner picked (2026-12-20)

From `GAPS.md` › "Upstream fixes that apply to mdmail", "Ideas from the same releases". You may read how Bulwark
1.23 and 1.24 behave, but write your own code and wording.

- **M1: "Did you mean gmail.com?"** When a recipient's domain is one or two typing slips away from a common mail
  provider's (gmail.com, googlemail.com, outlook.com, hotmail.com, live.com, yahoo.com, icloud.com, me.com,
  proton.me, protonmail.com, gmx.de, gmx.net, web.de, yandex.com, yandex.ru, mail.ru, aol.com) and not a domain the
  user already writes to (contacts, recent recipients, own accounts), the composer shows a hint at that recipient
  with a one-click fix. It never blocks or delays Send. Test the matcher (gmial.com, gmail.co, hotnail.com; not
  gmail.com itself, not a known domain, not a short real domain such as gmx.at).
- **M2: "You replied on ..."** above a message the user has answered, in the reader and the conversation view:
  "You replied on 12 Dec 2026, 14:05", clicking it opens that reply. Find the reply by `In-Reply-To` or
  `References` in the user's mail (the `$answered` keyword alone has no date). Show nothing when the reply can't be
  found; fetch nothing extra if this costs a request per opened message beyond one small query.
- **M3: a reply marks the conversation's earlier unread mail read.** When a reply is sent, the unread messages of
  the same conversation that came before the answered one become read. Not the newer ones, and not when the user
  turned off marking as read (find the setting).
- Not in this job: dragging a message out as `.eml` (it needs a newer `winit`, see the plan).

### Part B: bug leftovers, as far as time allows

Each from `GAPS.md`; most are traced only (*guess*). Check first, and skip what doesn't hold, with proof.

- **B1:** a shared mailbox whose account name is not an address still counts as nobody's, so a reply there can go
  to the mailbox (`shared_mailbox_email`, `src/ui/window/composing.rs`; the calendar asks `Principal/get`; reuse
  that).
- **B2:** when `Principal/get` fails, a meeting in a shared calendar is organised by the user without a word, and
  guests may get no invitation. Say so to the user (the calendar's existing error line) instead.
- **B3:** two servers with the same short account id could give the wrong shared address (*guess*). Key by
  server and account.
- **B4:** any refusal of a signature field reads "too long"; show the server's own reason when it is not about
  length.
- **B5:** an answer from a conversation card that is still loading (`rx.cards.then`,
  `src/ui/window/thread_web.rs`) opens even when the user started something else meanwhile; `load_and_answer` has
  the checks it lacks. Reuse them.
- **B6:** Sieve (`src/sieve.rs`): a filter save drops a `require` above the metadata and the section's `# END`
  line of a Bulwark 1.24 plugin section (`parse`, `external_blocks`), so Bulwark no longer knows the section and the
  server may refuse the script. `skip_if` doesn't skip a `text:` string in an `if` test, so a hand-written rule
  with a brace inside one is cut in two on save. `vacation_include_of` reads an `include` line inside the
  auto-reply's own text. Round-trip tests: parse, save, compare.
- **B7:** `post()` in `tools/upstream_watch.py` can cut a long issue inside a code block, which then shows the
  hidden marker. Cut outside code blocks. (Don't run `upstream.yml`; test the function locally.)
- **B8:** vCard (`src/vcard.rs`): import and export drop custom `X-` properties; a partial birthday (no year) is
  lost on edit. Keep both, with round-trip tests.
- **B9:** Settings leftovers in `GAPS.md` › "Open" item 6, and item 7 (a drag onto the folder the mail is already
  in shows "Move to Inbox"). Do them in the order listed there; skip the "Use defaults" sync item, which changes the
  wire format.
- **B10:** Excel paste leftovers in `GAPS.md` › "Later (0.19.1 reviews)" (one-row or one-column tables paste as
  lines, an all-empty range pastes a picture) and the composer table items in "Later (0.19.0 reviews)"
  (`pad_tables`).

### Part F: unreliable tests

- **F1:** `the_shell_runs_in_servo` fails now and then at "a drag selects the text" (`src/ui/webview/servo.rs`):
  nothing is selected after 30 seconds of repeated drags. It fails mostly on the macOS runner, also on Linux. The
  retry added in commit `8388f2b3` was not enough. Find out from the code and from CI logs whether the drag is
  really lost (a bug the user could meet: then fix it) or the test is racing the page (then make the test wait for
  the right signal, without making it weaker). The Servo workflow on this pull request runs it on all three systems;
  use that, but don't re-run a job just to get it green.

### Part R: a report, no code

- **R1: which files came from Bulwark.** For the owner's licence decision: go through every file that mentions
  Bulwark (`git grep -il bulwark -- src ui tools`, about 133 files), compare with Bulwark's source where it says it
  follows or ports something, and sort each into: **ported or copied** (code or text taken over, also translated
  into Rust), **behaviour only** (does the same thing, own code), or **unclear**. Known so far: `src/email_dark.js`
  says it is a port of Bulwark's `lib/email-dark-mode.ts`; `ui/settings-schema.json` was extracted from Bulwark's
  settings components and English text by `tools/extract_settings.py`. Put the result in the pull request's text, not
  in a file, with one line per ported or unclear file and a count for the rest. This is not legal advice; say
  that. Change no code for it.

## Not your job

No merge, no release, no tag, no version change, no marking the pull request ready, no closing other pull requests.
Don't wait for answers: decide, and note it.

## End

1. When you have done what you can, do **one** strict review of your whole diff against this file: bugs, missing
   tests, rule breaks, anything that changes what an existing user sees beyond the items. Fix what it finds.
2. Then **one** check of those fixes. Don't start a third round; list anything left in the pull request.
3. In the last commit, delete `TASK.md`. Wait for that commit's CI (and the Servo workflow, if it runs) to finish.

## Final report (also the pull request's text)

- Per item: done, partly done, skipped or wrong, and why; what changed, and the test that failed before the fix.
- Decisions you made (E1 not saved, any crate you didn't use, C10's numbers).
- The CI result with the commit it ran on, and every failure with the proof that it is the known one or not yours.
- What is open or wasn't checked. Always: **nobody tried this in the running app, nor on Windows or macOS by
  hand**; and which items have a visible change the owner must look at (at least E1, E2, M1, M2).
- The R1 report.
- Other faults found on the way.
