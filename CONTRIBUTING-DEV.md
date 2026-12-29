# Developer notes

## Documents

| File | What it holds |
|---|---|
| [ROADMAP.md](ROADMAP.md), [GAPS.md](GAPS.md), [docs/REVIEW-FINDINGS.md](docs/REVIEW-FINDINGS.md) | plans and decisions, open faults, low findings |
| [docs/MISSING-FEATURES-2026-12.md](docs/MISSING-FEATURES-2026-12.md), [docs/FEATURE-CUT.md](docs/FEATURE-CUT.md), [docs/ARCHIVE.md](docs/ARCHIVE.md) | ideas to pick from, cut features, archived features and how to restore them |
| [docs/AI-AGENT.md](docs/AI-AGENT.md), [docs/AI-ASSISTANT-SPEC.md](docs/AI-ASSISTANT-SPEC.md) | what the assistant can do, how it is built |
| [JMAP-COMPLIANCE.md](JMAP-COMPLIANCE.md), [docs/SYNC.md](docs/SYNC.md) | talking to the server, sync between devices |
| [docs/SERVO-READER-PLAN.md](docs/SERVO-READER-PLAN.md), [docs/webview-seams.md](docs/webview-seams.md) | the Servo engine, how pages sit in the window |
| [docs/PORTING.md](docs/PORTING.md), [docs/RELEASING.md](docs/RELEASING.md), [docs/UPSTREAM.md](docs/UPSTREAM.md) | macOS and Linux, releases, new Stalwart and Bulwark versions |
| [docs/CRATES-PLAN.md](docs/CRATES-PLAN.md) | libraries to use or to avoid |
| [design/README.md](design/README.md), [design/MOTION.md](design/MOTION.md), `docs/mockups/` | look, motion, screen mockups |
| [docs/HISTORY.md](docs/HISTORY.md) | the past, and where old documents are |

## Safety rules

- **Tests never use the real screen, mouse, keyboard focus or profile.** They run in a background window on their own profile.
- **Mail is hostile input.** No script from mail runs, `base` and `meta refresh` are removed, remote content stays off until allowed, and
  every decoder has a size limit.
- **A key or password goes only to the origin it belongs to.** Redirects are followed by hand.
- **When a send gets no clear answer, it may have gone out.** Look in Sent and never send again blindly.
- **Signing out** removes that account's caches and page data.

## Privacy check (pre-push hook)

This repository is public. `tools/privacy-check.sh` stops a push that carries personal data. It looks at every pushed commit and tag:

- **content:** each file and each line added by each commit, also when a later commit removes it, for private patterns, home folders of
  real users, private keys and tokens. Text with NUL bytes (UTF-16) is refused unless the file type is on the script's list;
- **names, messages and addresses:** every e-mail address must be a GitHub `noreply` address, `noreply@anthropic.com` or
  `noreply@openai.com`.

Turn it on once per clone:

```sh
git config core.hooksPath .githooks
```

The private patterns are in `.local/privacy-patterns.txt` in the **main checkout**, which git ignores; linked worktrees use the same file. Its
first line is one extended regular expression, saved as UTF-8. Only ASCII letters match without regard to case, so list every spelling of a
name. The script never reports "clean" when that file is missing or broken (exit code 2).

```sh
sh tools/privacy-check.sh --worktree   # files on disk
sh tools/privacy-check.sh              # HEAD and commits not on origin
sh tools/privacy-check.sh <rev> <base> # the tree at <rev> and the commits <base>..<rev>
sh tools/test-privacy-check.sh         # its own test
```

Compressed and other binary files are not decoded. Check those by hand.

## Parity table

`spec/parity.csv` compares mdmail with Bulwark, one row per feature. `python tools/parity-check.py` checks it and prints the counts.

- `done` needs a place in `src/` that really runs the feature. `wont-do` needs the reason. `unverified` means built, not tried live.
- `phase` is left over from an older roadmap; 0 means nothing is left to do.

## Environment variables

For tests and diagnosis. None is needed to use mdmail.

| Variable | Effect |
|---|---|
| `MDMAIL_PROFILE=<name>` | a separate profile with its own settings, caches and sign-ins |
| `MDMAIL_AUTOMATION=1`, `MDMAIL_AUTOMATION_PORT` (8792) | test commands over loopback; never on the default profile |
| `MDMAIL_DEMO=1`, `mockups`, `mockups-html` or `mockups-banners` | made-up data without a server; needs `MDMAIL_AUTOMATION=1` and a profile of its own |
| `MDMAIL_WEBVIEW=servo`, `system`, `windowed` or `layers` | picks the message engine or, on Windows, how pages are shown |
| `MDMAIL_SERVO_LIBRARY`, `MDMAIL_SERVO_LOG=1` | where the Servo library is; log its loads and console lines |
| `MDMAIL_WEBKIT_GPU=1`, `MD_SHADOW=none` | Linux: let WebKitGTK use the graphics card; draw no window shadow |
| `MDMAIL_RICH_COMPOSE=0` or `1` | forces the plain-text or formatted composer |
| `MDMAIL_UPDATE_KIND`, `MDMAIL_UPDATES_DIR` | update tests, with automation on: the kind of installation, where downloads go |
| `MDMAIL_JMAP_TRACE=<file>` | logs JMAP method names, never content |
| `MDMAIL_SHOTS_DIR`, `MDMAIL_STARTUP_SHOT` | where automation may save pictures; a picture of the first frame |
| `MDMAIL_SETTINGS_RENDER_OUT`, `MDMAIL_TEST_UI_FONTS` | the Settings tests: save their pictures; fonts to measure with |
| `MDMAIL_TEST_STALWART_PORT`, `MDMAIL_TEST_ALICE_PASSWORD`, `MDMAIL_TEST_BOB_PASSWORD`, `MDMAIL_SETTINGS_DISPOSABLE` | live tests against a throwaway server ([docs/UPSTREAM.md](docs/UPSTREAM.md)) |
| `MDMAIL_TEST_BULWARK_DIR`, `MDMAIL_TEST_BULWARK_SCRIPT` | filter scripts made by Bulwark, for the round-trip tests |
