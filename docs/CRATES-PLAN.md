# Libraries: what to use, what to keep

Which hand-written parts an existing Rust crate or the toolkit (`markdown-shared-rs`) could replace. From a survey on 2026-12-20;
check versions and advisories again before starting. The ten first switches are done (0.20 to 0.22) except the two under "Decided
against for now".

**Rule:** before writing a general-purpose part, such as a parser, file format, sanitizer or protocol helper, look in
`Cargo.lock`, then on crates.io, and try the best candidate on real input.

`advisories.yml` checks both lockfiles against RustSec every week.

## Decided against for now

- **The assistant's Markdown** (`src/assistant/markdown.rs`) on the toolkit's `mdshared-md-core`: its parser handles the `email` drafts
  differently while text streams in. It would save about 1,150 lines.
- **`cargo-nextest`:** 4.6 times slower in a trial, because it starts a process for each test.

## Worth a trial

| Idea | Crate | Try it on | Go ahead if |
|---|---|---|---|
| Clean quoted HTML with a maintained library | `ammonia` 4.2.5 or later (brings `html5ever`) | our sanitizer tests; replies from Gmail, Outlook, Apple, Proton; saved drafts | same visible text, quotes and draft marks kept, nothing remote left |
| iPhone photos | `heif-oxide`, else `heic-rs`, both very new | 12 to 48 megapixels, cut-off files | right colours and rotation, bounded memory |
| First page of a PDF as a thumbnail | `hayro` | invoices, scans, locked and broken files | page 1 matches WebView2 in reasonable time |
| Crash and error log | `tracing-subscriber`, `tracing-appender` | a forced crash in a worker thread | no mail text, addresses or tokens in the file |
| Names sorted the Turkish way | `icu_collator` | "Çağla" before "Zeynep" | the program grows by an acceptable amount |
| Formatted text in `winmail.dat`, and `.msg` | `compressed-rtf`, `msg_parser` | real Outlook files, files that claim huge sizes | sizes are checked before memory is reserved |
| Hostile-input tests | `proptest` | TNEF, vCard, mailto, Sieve, BIMI, sanitizer | a useful run fits in CI |
| Repeat rules against a second opinion | `occur`, for tests only | random rules, real calendars | |
| Spell check on macOS and Linux | `NSSpellChecker`, `spellbook` | Turkish, German, English | dictionaries can be found or shipped |

## Only when something else changes

| Idea | Crate | What would start it |
|---|---|---|
| All dates and times | `jiff` in place of `chrono`, about 100 files | new code uses `jiff` already |
| One HTML parser for drafts and quotes | `html5ever` or `scraper` | the `ammonia` trial succeeds |
| Saved sign-ins | `keyring-core` and its stores | the `zbus` advisory in [GAPS.md](../GAPS.md); a mistake here signs people out |
| Drag an attachment out, drop the `softbuffer` fork | `winit` 0.31, next `softbuffer` | both are stable |
| Better right-to-left text and kerning | `parley` 0.14, in the toolkit | the next text change there |
| Linux web view | `wry` 0.58 with `gtk` 0.19 | the next Linux round |
| Zips over 4 GB | `zip` | someone meets the limit |
| Read PGP or S/MIME mail; import PST; offline mail | `pgp`, `cms`; `outlook-pst`; `rusqlite` | an owner decision |

## Toolkit pieces not used yet

- `search::Search` for the title row's search card, which is drawn and tested by hand (`src/ui/window/searching.rs`). With it come
  tooltips for cut-off rows. Large.
- `SelectableText::with_windowed_wrap` and `LongText` for View source, so it can show more than its 2 MiB limit. Large.
- `Area::with_hit_clip` and `on_event_in` for Notes in the contact editor, whose hidden part still takes the pointer. Medium.
- `taskbar::Overlay` for the unread badge. Small.
- `exchange-required` in `mdshared-app`: a macOS update fails cleanly where the disk cannot swap bundles. A choice, small.

## Keep ours

- **The toolkit** with its painter, menus, tray and charts. `gpui` is the strongest alternative, but moving means rewriting about
  111,000 lines.
- **The message editor.** No editor crate has blocks, quotes and merged cells.
- **In-place HTML work** (`mailview.rs`, `dark_mail.rs`): `html5ever` does not report byte positions.
- **JMAP, OAuth, push, the AI connections and the updater.** Most of that code is recovery, Stop, key protection and approvals.
- **vCard.** `calcard` lost Apple labels, birthdays without a year and "preferred" marks.
- **Authentication results, BIMI, Sieve, mbox, TNEF, DNS, duplicate contacts, address lists, CSV preview.** The crates are missing,
  stale or do less.
