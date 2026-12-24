# Cloud handoff: settings fixes (2026-12-12)

For a Claude Code cloud session fixing the broken settings found by the settings audit. The audit
is in [`reviews/settings-audit-2026-12-12.md`](reviews/settings-audit-2026-12-12.md). It was written by
a GLM worker reading the code. **Its claims are leads, not facts:** only items 1 and 2 below were
confirmed in the code. Read `CLAUDE.md` first.

The audit's missing-feature tables (Bulwark, Stalwart) are **not** part of this work. The owner
picks from them later.

## Status (2026-12-12, end of the cloud session)

All six groups are done as draft PRs. Nothing is merged or tagged, and `main` is untouched.

| Group | Branch | PR |
|---|---|---|
| 1 | `fix/trusted-senders-book` | #47 |
| 2 | `fix/settings-sync-values` | #48 |
| 3 | `fix/device-only-sections` | #49 |
| 4 | `fix/security-page-rows` | #50 |
| 5 | `fix/unsaved-guard` | #51 |
| 6 | `fix/settings-search` | #52 |

Each branch passed `cargo check --locked --all-targets` and the whole `cargo test --locked` suite
here before its last push. CI covers Windows and macOS.

**Review.** Each PR had an independent review (Fable) of its diff against this file, then fixes
and a re-review, repeated until no high or medium finding was left in the PR's own change. Each PR
description has a "Review follow-up" section with what changed and what was left. Changes after
review, in short:
- #47: sign-in and account switch force the address book read; the open message's images are
  decided again when the book loads; turning the switch off while signed out says nothing was copied.
- #48: `allMailFolderIds` now also syncs through Inbox sync, per account; unsent reply-only and
  All mail edits carry into Files sync; `tintListRowsByAccount` accepts Bulwark's true/false.
- #49: a one-time upgrade turns Mail and Calendar "This device only" on where Preferences was on
  (marker `deviceSync.switchesByPage`), so nothing that was kept local starts syncing;
  `allMailFolderIds` stays under the Mail switch.
- #50: the two-step secret and setup link show under their labels again.
- #51: a refused forwarding change keeps the typed address counted; the template Save flag can't
  stick; untouched templates with a comma in a name aren't flagged.
- #52: `switch account` turned out to be dead and is removed (it was rejected at first); a typed
  "spam" shows only Message list's spam rows.

**For the owner to decide.**
- #48 and #49 both add tests at the end of `src/device_sync/local.rs`. Whichever merges second
  needs that block resolved by keeping both.
- #48: "Use defaults" for All mail folders doesn't travel through Inbox sync, and another device's
  next push brings the old selection back, as with the other per-account lists. It is pinned in a
  test. Fixing it needs an explicit reset marker on the wire; an attempt with an empty map was
  backed out because it could wipe another device's selection.
- #48: `enableCrossAllView` and `tintListRowsByAccount` newly sync, so the first device to push
  after the upgrade sets them for the others once.
- #49: `deviceSync.only.mcp` is untouched, as asked.
- #51: re-reading the Out of office page still replaces a typed, unsaved forwarding address with
  the stored one. That behaviour is pinned on purpose by
  `a_typed_forward_address_gives_way_to_the_stored_one` (from `2983025d`), so it was left.

**Low findings left** (not fixed, listed for later):
- #47: under the Block policy, "Always from this sender" can be re-blocked if the book read lands
  first; a failed read of the previous account can show its warning in the new session; nothing
  refreshes the book on a contacts push.
- #48: a Bulwark `true` for "Tell accounts apart" shows as "Coloured dot" in the select (the list
  draws it as tint); a selection still under a legacy alias key isn't seen by Inbox sync until
  `migrate_all_folders` runs.
- #49: no invariant test that every key that changed switch is covered by the upgrade.
- #51: after a refused forwarding change, typing the stored address back hides the unsent Keep in
  inbox toggle from the guard.
- #52: other page aliases ("admin", "retention") still open their whole page.

## Setup

- Repo: `https://github.com/Kaan88/mdmail` (public). The toolkit `markdown-shared-rs` is a public
  git dependency pinned in `Cargo.toml`. Leave the pin alone.
- Linux packages (from `.github/workflows/ci.yml`):
  `sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libxkbcommon-dev libfontconfig1-dev libfreetype6-dev libssl-dev pkg-config clang hunspell libx11-dev libx11-xcb-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxcursor-dev libxrandr-dev libxi-dev libxkbcommon-x11-dev libwayland-dev libdbus-1-dev libxdo-dev libayatana-appindicator3-dev`
- Before pushing: `cargo check --locked --all-targets` and `cargo test --locked` (whole suite).
  There is no Windows or macOS here, and no Stalwart account: CI on the pushed branch covers the
  three systems. `src/settings_wiring_tests.rs` already checks that every settings row is read by
  some code; extend it where that is the cheapest test.

## Rules

- Start every branch from the current `main`. On 2026-12-12 that is `ab20c170` or later.
- **Check each item in the code before changing anything.** If the audit is wrong, don't fix it.
  Say so in the PR description with the `file:line` that shows it.
- **One branch per group below**, named `fix/<slug>`. Keep each change limited to its group, and
  don't refactor around it.
- **No feature may be lost.** Don't remove a settings row or a synced key unless the item says so.
- **Push the branch and open a draft PR** titled after the group. The description gives:
  - what changed, item by item;
  - the items rejected because the audit was wrong;
  - what you could not check (anything visual, Windows/macOS only, or needing a live server);
  - a `## Changelog` section with one user-facing line.
  Don't edit `CHANGELOG.md` itself, so the branches don't conflict.
- **Never merge, never tag, never push to `main`.** Don't touch the release workflow, the
  installer, the exe's version resource or `tools/write-hub-txt.ps1` (installed copies update from what it writes).
- Add a regression test for each fix where it doesn't need a window or a server.
- If CI fails on your branch, fix it. If an item turns out to need a new subsystem or a toolkit
  change, stop. Write what you found in the PR description and go on to the next item.
- Plain, short commit messages ending with the `Co-Authored-By` line.
- Reviews happen later in the owner's local session (ChatGPT Pro, then fixes, then merge).

## Groups, in order

### 1. `fix/trusted-senders-book` (confirmed)

With **Sync with address book** (`trustedSendersAddressBook`) on, which is the default, the server's
"Trusted Senders" address book is never used. `trustbook::refresh()` (`src/trustbook.rs:648`) and
`trustbook::toggled()` (`src/trustbook.rs:778`) have no production callers, and `settings_applied`
(`src/ui/window/settings_view.rs:737-792`) has no arm for the key. So:
- the server list is never loaded after sign-in or an account switch;
- removing an address fails;
- turning the switch on doesn't file local entries into the book, and turning it off doesn't copy
  book entries back to local.

Fix:
- call `refresh` when an account's session is ready and when the Privacy page opens;
- call `toggled` when the setting changes;
- keep it off the UI thread, as the rest of `trustbook` does.

Test: switching the setting calls the migration both ways, and a loaded book feeds the trust check.

### 2. `fix/settings-sync-values` (first item confirmed)

- **`tintListRowsByAccount` (confirmed).** Its options are `dot` / `tint` / `none`, but
  `ui/settings-schema.json:604` has `"default": false`, so `settings_sync::kinds()` types it as a
  boolean (`src/settings_sync.rs:149`). Inbox sync (`src/settings_sync.rs:197, 221`) and Files sync
  (`src/device_sync/local.rs:1555-1563`) then reject every real value, so it never syncs. Fix the
  default to the string the code treats as default, and check that an old stored `false` still reads
  as before.
- **`showAccountDot`.** No settings row, but still synced (`src/settings_sync.rs:116`) and still read
  at `src/mail.rs:679`. A leftover `false` silently turns "Coloured dot" into nothing. Stop reading
  it. Keep accepting it on receive, so older devices don't error.
- **`showCleanSpam`.** Its row is gone and `Config.show_clean_spam` (`src/ai.rs:11`) has no
  production readers, but Files sync still carries it (`src/assistant/config.rs:1138`,
  `src/device_sync/local.rs:922-935, 1300`). Stop syncing it.
- **`replyOnlyIdentities` migration.** `Snapshot::migration()` (`src/device_sync/local.rs:1336-1341`)
  rewrites legacy account keys for `preferredIdentityIds` but not for `replyOnlyIdentities`, so they
  are dropped. Migrate both. `catalog.rs:345` also labels `server.ident.offer:*` "This account" where
  it should say it syncs for this account.
- **All mail (`enableCrossAllView`, `allMailFolderIds`).** Neither key is in the schema or
  `settings_sync::EXTRA` (`src/settings_sync.rs:113-129`), so Inbox sync skips them while their
  neighbours `enableUnifiedMailbox` and `unifiedCrossAccount` sync. Files sync splits them across
  sections. Make both engines treat them like their neighbours.

### 3. `fix/device-only-sections`

Device sync's "This device only" switches don't cover what their labels say.
- **`deviceSync.only.calendar`.** `pref_section` (`src/device_sync/local.rs:107-113`) only routes
  keys starting with `calendar`, plus birthday and shared colours. Six Calendar-page settings keep
  syncing under `preferences`: `defaultEventLength`, `showWeekNumbers`, `showTimeInMonthView`,
  `showBirthdayCalendar`, `enableCalendarTasks` and `showTasksOnCalendar`.
- **`deviceSync.only.mail`.** `pref_section` (`src/device_sync/local.rs:114-122`) puts
  `doNotDisturb` under `mail`, but leaves Message list, Reading, Composing and folder settings under
  `preferences`. Route by settings page, not by key prefix.
- **Device-local states.** `doNotDisturb`, `calendarViewMode` and `protocolOpenMode` are device-local
  in Inbox sync (`settings_sync::DENY`, `src/settings_sync.rs:73-76`), yet Files sync syncs them
  (`src/device_sync/local.rs:100, 1571-1575`). Make Files sync honour `DENY` for these.
- **Desktop app settings.** `desktop.closeToTray`, `protocolOpenMode` and `desktop.autoUpdate` sync
  under Files sync (`src/device_sync/local.rs:63-64, 1575`), while their neighbours
  (`desktop.startAtLogin`, …) don't. Make every `desktop.*` setting device-only.
- **"This device only: MCP server list" (`deviceSync.only.mcp`).** It syncs `<config_dir>/mcp.json`,
  which nothing in mdmail reads or writes (`src/device_sync/local.rs:1015-1027, 1271-1287`). **Don't
  remove it.** Note it in the PR as an owner decision.

### 4. `fix/security-page-rows`

- **Two-step sign-in setup.** `server.sec.totp.secret` and `server.sec.totp.uri` are `textarea` rows
  (`src/security.rs:517, 519`). Clicking one opens an editable box with a Save button, and the edits
  are ignored (`src/security.rs:613`, `src/ui/settings_page.rs:1706-1715`). Show them read-only and
  selectable, with the existing Copy link.
- **Encryption at rest algorithm.** The audit says Stalwart `v1.2.4`, the release mdmail tracks
  (`docs/UPSTREAM.md`), accepts only `Disabled`/`Enabled`
  (`crates/registry/src/schema/structs.rs:3434-3437` in Stalwart). If so, `AES-256` and `AES-128`
  (`ALGOS`, `src/security.rs:471`) always fail, and mdmail then asks for Server default
  (`src/security.rs:647-652`). Check that in Stalwart's source at that tag. If it holds, offer only
  the choices the server accepts.

### 5. `fix/unsaved-guard`

`server_settings::unsaved_forms` (`src/server_settings.rs:1962-1980`) warns about unsaved typing in
the out-of-office message, the filter editor and the identity editor. It doesn't cover Composing →
Email templates (`tpl_*`) or Out of office → Forward to (`fwd_typed`). Add both.

### 6. `fix/settings-search`

The audit's Table 2 lists every settings-search entry that leads nowhere or to the wrong control.
Fix each one: remove a dead alias, point it at the right control, or drop a term that promises a
feature mdmail doesn't have. Examples:
- `show for clean mail` and the Reading `spam` alias: leftovers from the removed `spam.showClean`;
- `csv`: Import contacts only reads vCard;
- `swipe`: mdmail has no swipe actions;
- `flash`, `blink`, `dock bounce`: these lead to the unread badge;
- `minimize to tray`;
- `quiet hours`: this leads to the manual Do Not Disturb switch;
- `empty trash`: this leads to the Delete action;
- `switch account`, `recover drafts`;
- `reply-only` / `replies only`;
- `template preview`;
- `source code` / `beta channel`;
- `chat history` when nothing is archived;
- `refresh` on Security;
- the empty "This device only" section in demo mode.

Also make **Email templates** (`src/server_settings.rs:1307`) and **Server rules**
(`src/server_settings.rs:688`) findable: today neither is in `src/ui/settings_page/catalog.rs`.

Test: a table-driven search test that each fixed query lands on the right page and row.

## Not in this round

- **Reduce motion and "Use my font and colours: With more contrast".** On macOS and Linux the
  "System" choice can't read the OS setting (`src/a11y.rs:161, 181, 190-192`). Accessibility work is
  paused by the owner until a later stage, so leave it.
- The audit's "Inconsistencies A" (settings saved locally that the server could own) are design
  changes, not fixes. The owner decides with the missing features.
