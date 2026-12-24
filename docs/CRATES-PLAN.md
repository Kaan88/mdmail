# Crates plan

Which hand-written parts of mdmail an existing Rust crate would do better, and in what order to change
them. From a survey on 2026-12-20 of the whole app and the toolkit (four research passes over interface,
editor and HTML, mail/calendar/contacts, platform and AI). Versions and advisories are as of that day:
check them again before starting an item.

**Rule from now on:** before writing a general-purpose part (parser, file format, sanitizer, protocol
helper), look in `Cargo.lock`, then on crates.io, and try the best candidate on real input.

How a fault is known: **run** = reproduced with a test; **code** = read in our code, not run;
**source** = confirmed at the crate's or the advisory's own page.

## Part 1: easy switches

Owner's go (2026-12-20): all ten, at the same time as Excel tables and avatar caching, after the release
that follows 0.19.1. One pull request each; this is the order to merge in. Sizes: S = a small change, M = a
normal feature-sized pull request.

| # | Change | Crate | What gets better | Size |
|---|---|---|---|---|
| 1 | **Upkeep** | `url` 2.5.9 (lockfile only); `cargo-deny` weekly in CI for both lockfiles | Closes RUSTSEC-2026-0592 (a crafted address can crash the app; source). mdmail has no advisory check today | S |
| 2 | Done (#176) **Time zones** | `jiff`, zone conversion only | `chrono-tz` is unmaintained and its rules are from March 2025 (source): Vancouver, Alberta and Manitoba dropped the clock change in 2026, so our winter times there are an hour off (run, against IANA 2026f) | M |
| 3 | Done (#176) **Domain list** | `psl` | `avatars::root_domain`, `body_menu::registrable_labels` and `auth::aligned` use the full public list. Today `firm.com.pl` becomes `com.pl`, and two servers on `duckdns.org` count as the same one (`auth::same_server`) (run) | S |
| 4 | Done (#176) **Text decoding** | `mail-parser` (ours already), `chardetng` | One entity decoder and one charset decoder. `&uuml;` and the like no longer show raw (run). Turkish (1254) text files read right, also when the file names its charset, which we ignore today (run); `winmail.dat` names too (code). Also fix a missing `</head>`, which empties the quote and the text view (our code; run) | S-M |
| 5 | Done (#176) **Search without accents, file types** | `icu_normalizer` (ours already), `mime_guess` | "sumeyye" finds "Sümeyye", "istanbul" finds "İstanbul" (add a rule for `ı`); .odt, .heic, .7z, .mov, .json, .md are sent with their real type (all run) | S |
| 6 | Done (#176) **Upright photos** | `image` (ours already) | Phone photos follow their rotation tag (code: nothing reads it). One shared decode function instead of four | S |
| 7 | **Excel tables** | `clipboard-win` (in the tree), `css-inline`, `color` | The owner todo in `GAPS.md`: read the whole clipboard, turn Excel's classes into cell styles, parse the colours (`gold`, `lightblue` and `rgb(0 0 0)` are dropped today; run). Widths and merged cells stay our own work | M |
| 8 | **Assistant Markdown** | the toolkit's `mdshared-md-core` (ours already) | Drops about 1,150 lines of a second Markdown parser; keep the `email` draft block and the link rules | M |
| 9 | Done (#176) **Small duplicates** | `percent-encoding` and `ring` (both in the tree) | Four URL encoders become one; `sha1` goes. Seven file savers use `settings::write_text` (syncs, unique name, retries), the settings-sync and calendar journals first | S |
| 10 | **Flaky tests** | `cargo-nextest` | Retries only the three tests named as flaky in `GAPS.md`, and reports them. Trial first: it runs one process per test. Never retry layout tests | S-M |

Found on the way, no crate needed: cap the size of one push event (`jmap::SseParser`; the assistant's reader
stops at 16 MiB), connect or delete `crashguard.rs`, remove the unused part of `src/rte/layout.rs`, and tag a
release only after `main` is green on macOS.

### Test inputs behind the "run" marks

Run on 2026-12-20 against `9d0b2508`. Each belongs in the pull request's own tests.

| Item | Input | Today | Should be |
|---|---|---|---|
| 2 | Vancouver, Edmonton, Winnipeg in January 2027 | -8, -7, -6 | -7, -6, -5 |
| 3 | `root_domain("mx.firm.com.pl")`, `("www.x.bel.tr")`, `("a.gov.vn")` | `com.pl`, `bel.tr`, `gov.vn` | `firm.com.pl`, `x.bel.tr`, `a.gov.vn` |
| 3 | `same_server("evil.duckdns.org", "mail.me.duckdns.org")` | true | false |
| 4 | `<p>&uuml;&ouml;&ccedil;</p>` in `reader_text`, `html_text`, `import`, `html_to_text` | codes shown raw | `üöç` |
| 4 | `&#8217;` in `html_to_text` | shown raw (the other three are right) | `’` |
| 4 | `<head>` never closed before `<body>`, in `quoted`, `reader_text`, `import` | empty | the body's text |
| 4 | `Sipari\xfe \xddstanbul`, `text/plain; charset=windows-1254` | `Sipariþ Ýstanbul` | `Sipariş İstanbul` |
| 5 | `match_rank("sumeyye", ["Sümeyye"])`, `("istanbul", ["İstanbul"])` | no match | match |
| 5 | `mime_for` with .odt .heic .7z .mov .json .md | `application/octet-stream` | the real type (.mp4 and .mp3 are right) |

## Part 2: potentials for later

### Worth a trial next

| Idea | Crate | Try it on | Go ahead if |
|---|---|---|---|
| Clean quoted HTML with a maintained library | `ammonia` >= 4.2.5 (brings `html5ever`, a real build cost) | our sanitizer tests, replies from Gmail, Outlook, Apple and Proton, saved drafts | same visible text, quote folding and draft marks kept, nothing remote left |
| iPhone photos inside mdmail | `heif-oxide`, else `heic-rs` (both under six months old) | 12 to 48 megapixel photos, truncated files | right colours and rotation, memory bounded |
| First page of a PDF as a thumbnail | `hayro` | invoices, scans, locked and broken files | page 1 matches WebView2, time and size acceptable. The full viewer stays |
| Links in plain-text mail are clickable | the toolkit's `autolink` | check first whether they already are | they go through the existing link checks |
| Crash and error log | `tracing-subscriber`, `tracing-appender` | a forced panic in a worker thread | no mail text, addresses or tokens in the file |
| Names sorted the Turkish way | `icu_collator` | "Çağla" before "Zeynep" | the program grows by an acceptable amount |
| Formatted text in `winmail.dat`, and `.msg` files | `compressed-rtf`, `msg_parser` | real Outlook files, files claiming huge sizes | sizes are checked before memory is reserved |
| Hostile-input tests | `proptest` | TNEF, vCard, mailto, Sieve, BIMI, sanitizer | a useful run fits in CI |
| Repeat rules checked against a second opinion | `occur`, as a test dependency | random rules, real calendars | - |
| Spell check on macOS and Linux | `NSSpellChecker` (`objc2-app-kit`), `spellbook` | Turkish, German, English | dictionaries can be found or shipped |

### Only when something else changes

| Idea | Crate | What would start it |
|---|---|---|
| All dates and times | `jiff` instead of `chrono` (about 100 files) | after item 2 has held up; new code uses `jiff` already |
| One real HTML parser for drafts and quotes too | `html5ever` or `scraper` | the `ammonia` trial succeeds. For pasting, the owner moved it to the release after 0.19.1 (2026-12-20) |
| Saved sign-ins through one library | `keyring-core` and its stores | `keyring` 3 becomes a problem: a mistake signs people out |
| Drag an attachment out to Explorer, drop the softbuffer fork | `winit` 0.31, next `softbuffer` (toolkit) | both are stable |
| Better right-to-left and kerning | `parley` 0.14 (toolkit) | the next toolkit text change |
| Linux web view stack | `wry` 0.58 with `gtk` 0.19 | the next Linux round |
| Trimmed code highlighter | `syntect` with fewer features (toolkit) | any toolkit release |
| Zips over 4 GB | `zip` | someone meets the limit |
| Read PGP or S/MIME mail | `pgp` (rPGP), `cms` | owner decision |
| Import PST files | `outlook-pst`, `mail-builder` | owner decision |
| Offline mail and search | `rusqlite` with its text search | owner decision (offline mode is cut) |

## Keep ours

- **The toolkit, painter, menus, tray, date picker, charts and icons.** `gpui` with `gpui-component` is now the
  strongest alternative, but moving means rewriting about 111,000 lines of interface code.
- **The message editor.** No editor crate found has blocks, quotes and merged cells, and all are very new.
- **In-place HTML work** (`mailview.rs`, `dark_mail.rs`): `html5ever` does not report byte positions.
- **JMAP, OAuth, push, the AI connections and the updater.** Most of that code is send recovery, Stop, key
  redaction and approvals, which no crate has.
- **vCard.** `calcard` left Apple labels raw, made a birthday without a year 1604 and filed "preferred" as a
  context (run). Its repository is said to be archived; look at `calcard-next` if this comes up again.
- **Authentication-Results, BIMI, Sieve, mbox, TNEF, DNS, duplicate contacts, address lists, CSV preview.** Existing
  crates are missing, stale or do less.

## Sources

Crate facts: crates.io and the crates' own source. Advisories: rustsec.org (RUSTSEC-2026-0592, -0543, -0555,
-0533, -0373). Time zones: IANA's NEWS and `chrono-tz` 0.10.4's bundled `tz/NEWS` (2025b).
