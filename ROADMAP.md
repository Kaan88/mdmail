# Barbican roadmap

**Goal: a functional Bulwark webmail 1.21.2 clone for the features one owner uses with their own Stalwart accounts, in a UI of its own.** Since 2026-11-25: Slint is being replaced by the owner's toolkit markdown-shared-rs, Barbican no longer copies Bulwark's look, and the features in docs/FEATURE-CUT.md are cut (the plugin platform among them). The AI assistant follows the owner's Thunderbird extension, not Bulwark. Since 2026-12-04 (v35) the team and organisation features are archived (docs/ARCHIVE.md) and the app serves one person.

Updated 2026-12-05 (T-003 folder picker and owner follow-ups); 2026-12-04 (v35 single-user reframe: GAPS.md lists only the open work; team features and the
deferred items are archived in docs/ARCHIVE.md); 2026-12-04 (v33 re-check of the open parity rows);
2026-12-02 (full catalogue audit); 2026-11-25 (feature cut, UI toolkit move, AI assistant spec; the
order below replaces everything after it); 2026-11-23 (0.1.0 released, schedule added), after the C#
port was dropped (PORT-PLAN-DROPPED.md).

**Inputs:**
- GAPS.md: the gaps still open for one owner, in plain order.
- CSHARP-LESSONS.md: what the C# port leaves us.
- docs/from-csharp/: Bulwark-referenced specs and the plugin catalogue (the web plugin bridge there is archived; we do not use it).
- docs/ARCHIVE.md: the archived team features, one revertable group each, and the deferred planning.

**A row is done** when it works end to end in the real app, matches Bulwark's behaviour (cite the Bulwark file:line), and is checked through the hidden automation channel. Server writes are checked live only on the test account.

Sizes: S = up to 2 days, M = up to a week, L = several weeks. Two tracks ran side by side until 2026-11-25:
- **A** builds the features.
- **B** built the plugin platform. **Cut on 2026-11-25** and removed from the code (docs/FEATURE-CUT.md).

---

## Order from here (2026-12-04)

`spec/parity.csv` records parity row by row. The v33 audit re-checked all 98 open rows against main `cb34cd1` using Rust call sites, the catalogue's Bulwark references, PLAN.md and the background demo's Settings dump. After the v35 catch-up the 361 rows read 234 done, 14 partial, 53 deferred and 60 wont-do. The release table and phase lists below are historical.

Reference documents: docs/FEATURE-CUT.md (cut, kept, later), docs/UI-TOOLKIT-EVAL.md (the toolkit move), docs/AI-ASSISTANT-SPEC.md (AI milestones M1-M15), docs/mockups/ (the approved look), PLAN.md (lane notes), review/fable/report.md in the coordinator's folder (the design review).

**Merged since the v29 catalogue audit**

- Message Move and Copy to account use the filterable toolkit folder picker [T-003]. Address overflow passed its end-to-end probes [T-005], and the app adopted the hosted composer menu and Calendar dropdown focus handling [T-007].
- Explorer file drops route to the composer, Files and Calendar [G-102]. Settings includes the nested tags switch [S-nestedTags].
- Mail groups rows by conversation in folders, search, shared accounts and unified views. The reader has TNEF, source, forward as EML, Save to Files, quick rules, phishing with Undo and search highlights. Folder controls, tree read, import/export, cross-account copy, hover actions and pins are wired.
- Calendar has invitation updates and cancellation, capped all-day rows, local iCalendar import, webcal refresh and reminders across sign-ins. Files has native and WebView2 previews, thumbnails, selection, conflict handling and ZIP download. Live updates outside mail and persisted notices are in place (shared mailboxes and shared calendars are archived since, see docs/ARCHIVE.md).
- The composer has spelling, custom send times, priority and CID restoration for supported drafts. Settings includes the rule editor, vacation templates, account details, security, storage and protocol handling. The assistant has the new tools and core, Claude Code bridge, docked panel, writing help and provider settings. (Templates, classifications and @mentions are archived since, see docs/ARCHIVE.md.)

**Before the polish pass**

1. **Rich compose and draft reopen (L).** Toolkit rich editing, formatting, links, image insertion and paste, and editing rich external drafts with CID parts. Waits for the toolkit IME part. [N-004, G-058] The rich editor is the default since 2026-12-09 (off with "Plain text only").
2. **AI panel rich transcript (M).** The selectable rich transcript on toolkit K-sel (#252, #255, #257). The panel's chat, cards and approvals are built. [AI-M13]
3. **Reader pages as composition layers, Windows (L).** Built on `feat/reader-layers` (2026-12-10, toolkit pinned to pull request 350's head `0e8d5ded`, to re-pin to main once 348 and 350 merge): the reader, card and Files pages are WebView2 composition controllers in the toolkit's layers, so menus, tooltips, dialogs and toasts draw over the live page; the windowed view stays as the fallback (screen reader, `MDMAIL_WEBVIEW=windowed`, a failed layer). S1-S10 status in [docs/webview-seams.md](docs/webview-seams.md); open: S6 keys and S8 DPI by hand, S3's one-step lead during a stepped resize (toolkit), S9 needs a toolkit way to attach WebView2's UIA provider.

**Future todos (owner decisions, 2026-12-05)**

- **Visual signature editor (S) [G-024].** Add visual editing for signatures, currently edited as sanitised HTML source.
- **Windows IME hand check (S) [G-091].** Verify composition, candidate placement and caret geometry with a real Windows IME.
- **Font pass (S) [G-092].** Compare font sizes and weights with Bulwark by view on the hidden desktop.

**External review 2026-12-09 (z.ai and Fable), checked:** [docs/reviews/2026-12-09-zai-fable.md](docs/reviews/2026-12-09-zai-fable.md). Noted only, not started. New High: Sieve body "does not contain" written as "contains" (Z40/F30). Corrections there apply to H1 (newest 500, real cut is `take(300)`), H4, H5, S1, L1 and the RSVP item below.
- Ranked item 15, done on `fix/reader-safety`: link hover bubble with the registered name in bold and an "Open this link?" question for a deceptive link (Z31/F39); macOS/Linux risky types and the macOS quarantine mark (F27, not built on mac/Linux yet); remote content no longer loads for a trusted From that is forged or in Junk (F38); Z52/F29 points 3-5 (bidi in chip names, `safe_file_name("a. .")`, ics line injection). Points 1, 2 and 6 of Z52 remain.

**Medium smalls, review item 17 (fix/medium-smalls, 2026-12-09).** Done: Z49 (`calendar.json` written by synced temp file and rename, never directly; `calendar.json.bak` read when the file is torn; the sign-out wipe removes the backup), Z69 (the filter editor asks before Close drops typing and counts in the unsaved-forms Save/Discard guard), F77 (a failed server page shows a Retry and says the read failed). Left: F62 (toolkit), F69 (accessibility, far future), F67. **F59 (toolkit, Linux only, not built here):** `show_main` calls `show_window()` and `focus_window()` in one call, but the window is mapped later (`reveal`), and the winit fork's X11 `focus_window` sends `_NET_ACTIVE_WINDOW` only when visible, so the request is dropped. Fix in the toolkit: `reveal` repeats the focus request after the map. Needs a run on a real X11 desktop.

**Task editor (fix/task-editor, 2026-12-09) [G-112].** Done: a Reminder choice (None, When due, 5/15/30 minutes, 1 hour, 1 day before; relative to the due date, shown only with one) and a Status choice (Not started, In progress, Completed, Cancelled) in the task panel. A reminder the choices can't show is kept untouched; a change edits the first alert and keeps the others; calendar default alerts become the task's own (`useDefaultAlerts` false). Repeating tasks: each open occurrence reminds (`reminders::due_between` expands the series by due date, skipping done, cancelled and left-out occurrences); ticking a series completes its first open occurrence through a recurrence override and the series only when none is left (Bulwark task-store), the list shows a series as its first open occurrence, a task that starts repeating gets its due date as start. Occurrences are keyed and expanded by start (due = start + the series' lead), as Stalwart and Bulwark write them; a tick offers Undo and unticking reopens the occurrence ticked last; the master is re-read before the write; Never clears the overrides too. Cancelled counts as finished in the list groups, the open count and the grid glyph. **Done (fix/task-repeat-grid, 2026-12-09):** the Custom repeat dialog is a shared component (`ui/repeat_dialog.rs`) used by the event editor (unchanged behaviour) and the task panel, whose Repeat list now ends in "Custom…" (Bulwark task-modal: the same recurrence editor, repeating from the due date; Done writes `recurrenceRules` through `task_patch`, a plain rule becomes its preset, Cancel changes nothing). The calendar grid shows every occurrence of a repeating task in the visible range (start-keyed, overrides kept, left-out ones gone, done or cancelled ones drawn finished); the task's mark on a grid chip is its box: it ticks that occurrence (`occurrence_progress_patch`, the series too when none is left open) and offers the same Undo; unticking reopens it. **Done (fix/task-subtasks, 2026-12-09):** subtasks as separate tasks (Bulwark #1048, `lib/task-subtasks.ts`): the link is the child's `relatedTo` {parent uid: {relation: {parent: true}}} (a bare relation counts as parent); the list shows each subtask right under its parent, indented per level up to four, in its top task's group, and a subtask whose parent is not listed, or a loop of parents, at the top level (`cal_extra::nest_tasks`). The panel's "Add subtask…" makes a task in the parent's list, linked to it; "Subtask of" sets or clears the parent (mdmail extra: tasks of the same list only, never itself or one of its own subtasks; other apps' relations kept). As in Bulwark, ticking or deleting a parent changes only that task (its subtasks stay, a deleted parent's go to the top level), moving it leaves the links, and there are no subtask counts or collapse. Steps (the checklist) stay as they were. Not in Bulwark either: several reminders, start date, categories, location, duplicate.

**Stalwart 1.x follow-ups (release check 0.16.27 → v1.2.4, 2026-12-08)**

mdmail already runs on Stalwart 1.x (x: objects, managed vacation script, photo blobs). Todo:
- **Source check against v1.2.4 (2026-12-09)**, detail in [docs/bulwark-1.22.2/stalwart-1.2.4-check.md](docs/bulwark-1.22.2/stalwart-1.2.4-check.md). Wrong in mdmail today:
  - **H3 (do first).** Server rules and mdmail's filters switch each other off: any write to Stalwart's `managed` Sieve script (WebUI or Outlook rules, junk lists, vacation) activates it unless the active script includes it (`stalwart/crates/email/src/sieve/rules/managed.rs@v1.2.4:243-250`). mdmail includes `managed` only when vacation is on (`src/sieve.rs:605`). Always emit `include :personal :optional "managed";`, before S5 (S).
  - **H5 (done, branch fix/plan-wave1; found by the Upstream workflow).** Fixed: the region stays first after `require` with both markers (`src/sieve.rs` `extract_server_rules`), the `server-rules` fixture passes the Bulwark round trip. Original finding: Bulwark 1.22's "Server rules (managed outside Bulwark)" region is moved after the user's rules and loses its end marker when mdmail saves the filters (not dropped; PLAN.md says this correctly), so the host's `include` may stop running; fix with H3. On the owner's own server it is Low. Known failure `server-rules` in `tools/bulwark-sieve/fixtures.json` (S).
  - **H6 (done 2026-12-09, `fix/device-sync-h6`: the write uses `request`, so a refusal re-reads and merges; a passphrase whose sync failed is kept for the next sync. With it F20: sync uploads only the newest AI chats (about 1 MiB); older ones stay on each device, are never sent as removals, and the status says only recent chats sync; oversized files are named; F21: a missing document offers a confirmed "Upload again", and the sync account is pinned when sync runs or is turned on. The text below is the original finding.)** Device sync: `Client::call` turns a method-level `stateMismatch` into an error, so `write_named`'s `Ok(false)` branch for the losing writer is never reached and the user sees "Someone else changed this at the same time". `live_device_sync_guard_and_push` (`src/device_sync/remote.rs:275`) fails about half the time (S).
  - **H4.** Since 1.2.0 `EmailSubmission/set` honours `ifInState` and answers `stateMismatch` (`stalwart/crates/jmap/src/submission/set.rs@v1.2.4:93-101`). send-guard's premise is outdated: keep its re-check for lost answers, the stale comments in `src/jmap.rs` (`:2680`, `:2810-2813`, `:2897`, `:2971`, `:3034`) are fixed (comment-only), so H4's comment part is done;, PLAN.md, still to do: PLAN.md and `src/reader_live_tests.rs:946-955`, which asserts the opposite; on `stateMismatch` re-read the state and retry once (M).
  - **H1.** Recover deleted items: since 1.2.3 the list also holds events, contacts, files and Sieve scripts (shown as "(no subject)"), and the query returns the newest 500 (no sort means id descending, and ids are time-ordered), so the proposed sort fix changes nothing; the real cut is `.take(300)` when the rows are drawn (`src/server_settings.rs:730`, `:904-909`). With S3 (S). **Done (fix/recover-items):** pages of 100 with the server's id-descending sort and a Load more button (the 300 cut is gone), each item labelled by its real type (Message, Event, Contact, File, Filter script).
  - **H2.** `x:ArchivedItem` needs the OAuth `full` scope, so a browser sign-in is refused on Recover; say so (S). **Done (fix/recover-items):** the page stays visible, explains it and offers Sign in again (password or app-password sign-in).
  - **S2, M2 (done, fix/plan-wave1)** S2 is one id: `sieve.connection-start` → `manage-sieve.connection-start` (`src/dashboard.rs:478`, `:535`). **M2** Admin Quota reads `quota`; Stalwart has `quotas.maxDiskQuota` and `usedDiskQuota` (`src/admin.rs:215`). **M3** the 2047-byte signature cap is stale (100 KB since 1.2.2). **M4** `GET /api/account` gives effective permissions and the edition, replacing error-text probes.
- **S1 (done: `src/oauth.rs` requests the scopes; the text below is the original finding).** OAuth sign-in doesn't request the Stalwart scopes added in v1.0.2 (`urn:stalwart:oauth:scope:security`, `…:settings`); without them, app passwords, API keys and account settings (`security.rs`) are likely refused. Request them in `oauth.rs` `pick_scope` (lines 61-69) when `scopes_supported` lists them; not `…:full`. Password and app-password sign-ins are unaffected. Confirm against the live server.
- **S2 (done: the one wrong id was fixed).** v1.0.1 renamed metrics to OpenTelemetry/Prometheus names; open the Admin dashboard (`dashboard.rs:679-687`, `x:Metric`) against 1.2.x once and fix ids if empty.
- **S3.** Restore deleted calendar events, contacts, files and Sieve scripts via `x:ArchivedItem` (v1.2.3), as mail already does (S).
- **S4.** Security page: list and revoke connected OAuth applications (v1.0.0) (S–M).
- **S5.** Block sender / never junk through server `x:BlockedSender` and `x:SafeSender` (v1.2.0) (S–M). First run the server once with `STALWART_UPDATE_ROLE_PERMISSIONS=true`.
- **S6.** Read receipts through `MDN/send`, and show incoming ones with `MDN/parse` (`urn:ietf:params:jmap:mdn`, v1.2.0), replacing the hand-built receipt in `mdn.rs` (S–M).
- **S7.** Resume large blob downloads with HTTP `Range`/`ETag` (v1.2.2) (S).
- **S8 (maybe).** Working hours from `x:CalendarSettings` (M); server mail rules `x:MailRule` instead of mdmail's own Sieve (L, design choice). Passkeys skipped.

**Bulwark 1.22.2 audit and Settings reorganisation (owner, 2026-12-09)**

Todo: see [docs/bulwark-1.22.2/PLAN.md](docs/bulwark-1.22.2/PLAN.md). Wave 1 fixes what is wrong
today (rules losing Delivered-to, masked addresses hidden without a word, the guest list that says "waiting" with no way to answer
and no explanation (F73, fixed 2026-12-09 by restoring group D), Admin on Community); then the Settings lanes in Bulwark's order.

Owner decisions (2026-12-09):
- A Settings page that signing in again would fix stays visible, with a reason and a "Sign in again" button; it is not hidden (F65, Z63).
- mdmail must work with whatever sign-in method the owner uses. For masked addresses: when the OAuth token lacks the `settings` scope, say "sign in again" instead of failing or hiding the section.
- Masked addresses are not Enterprise-gated: on v1.2.4 only ArchivedItem, Metric and Trace are. "Stalwart Community" does not explain a missing section.

**macOS and Linux reader bugs (owner, 2026-12-08)**

Todo:
- **M1 (macOS).** Moving from one message to the next shows the previous message for a moment before the new one (`src/ui/webview/macos.rs`, `reading.rs`). Hide or blank the web view until the new page has loaded.
- **M2 (macOS, maybe Linux).** Broken pictures in a message take up a lot of room: WebKit draws a bordered box with its `?` glyph at the picture's full given size, and a picture's alt text (even raw `<p>…</p>`) shows in it in dark text. Seen in a DxO newsletter. `BLOCKED_IMG_CSS` / `blocked_images` (`mailview.rs:456`) cover only blocked remote pictures; pictures that fail to load (or aren't remote, such as a `cid:` part that's missing) still get the engine's glyph and border. Draw them as the quiet placeholder too, or collapse them.
- **L1 (Linux), fixed.** The mail web view showed a dark rectangle and no content, and right-click didn't work in it (`src/ui/webview/linux.rs`). Fixed in 0.9.0 (`88d133fe`); the owner reports on 2026-12-09 that software rendering mode fixes the dark view and the missing right-click.
- **L2 (Linux, 0.9.0, owner 2026-12-09), still open.** Opening the window from the tray while it is windowed (not maximized) draws the shadow margin as an opaque black band, about 40 px on every side, instead of a transparent shadow. Likely the transparent visual or the margin's redraw is lost when the hidden window is shown again (toolkit `host-shadow`/`client-margin` with `run_gtk`; mdmail's tray show path in `src/ui/linux_host.rs`). Check whether `MD_SHADOW=none` avoids it, and whether a fix belongs in the toolkit.

**Appearance settings (owner, 2026-12-08)**

Todo:
- **A1.** Remove Mica and Acrylic entirely: they are still broken on Windows, and the toolkit's Mica shows on Linux too. Drop the "Window backdrop" setting (`settings.rs:488`, `:1544`, the Shape group at `:745`), `backdrop_for` and its tests (`window.rs:5989-6005`), the wiring test (`settings_wiring_tests.rs:375`), the Mica-specific paths in `window.rs` (`:2463-2470`, `:5740`), `settings_page.rs` (`frosted_hover`, `:2545`) and `platform/win.rs`, and draw the chrome opaque on every platform.
- **A2.** The Corner radius setting (`cornerRadius`, `settings.rs:486`, `:1541`) changes nothing. Make it reach rows, buttons, cards and menus, or remove it.

**Later: Bulwark 1.21.3 → 1.22.2 items (owner: later, 2026-12-08)**

- **Fixed 2026-12-09 (fix/task-editor, fix/task-repeat-grid). Bug, repeating tasks:** ticking a repeating task completes the whole series (`calendar_view.rs:1030`, `:1449`) and the grid shows only the base due date (`calendar.rs:536-549`). Bulwark 1.22.0-1.22.2 marks the occurrence in `recurrenceOverrides` and lists each series at its next open occurrence (M).
- Replying marks the original read, with a setting (1.21.3) (S). Withdraw a new-mail notification once the message is read in the app (1.22.2) (S/M).
- Folders: favourites (S), hide unsubscribed via `Mailbox.isSubscribed` (S), Empty folder for user folders reusing `empty_mailbox_snapshot` (S, done 2026-12-09 wave3/mail-actions), saved searches synced per account (M).
- Mail: Edit as new (S, done 2026-12-09), Archive after replying (S, done 2026-12-09), Delete conversation (S, done 2026-12-09 wave4/parity-smalls), Ctrl+Shift+C / Ctrl+Shift+B show Cc / Bcc (S, done 2026-12-09 wave4/parity-smalls), show received High/Low importance (S), delivery notifications by default and per message (S, done 2026-12-09 wave4/parity-smalls), "No tags" search filter (S), Ctrl+Shift+V plain paste if unbound (S).
- Calendar: create event from a message (S/M), default event length (S), event status (S), copy from a read-only calendar (S), location on tiles (S), per-event colour (S), overlap warning (S). Tasks: subtasks (M, done 2026-12-09 fix/task-subtasks).
- Unverified Bulwark fixes to check: marking a conversation read from its row; draft marker ignoring a draft in Trash; Empty Trash continuing past a refused message.

**External review fixes (ChatGPT review of 0.6.2 → 0.8.0, PR #18; verified against the code 2026-12-08)**

Fix first:
- **R1 (High).** The unsaved-Settings dialog's Save never runs the server save for out-of-office text/subject or the address (identity) form, only updates the cache (`server_settings.rs:1842`, `1074-1099`); `has_unsaved` ignores that cache. The editor's Done has the same gap. Add `server_settings::unsaved`, check it in `has_unsaved`, run `server.vacation.saveMessage` / `server.ident.save` from `settings_save_unsaved` (`settings_view.rs:338`).
- **R2 (Medium).** Reschedule treats a lost `create` response as failure and recreates or restores to Drafts (`jmap.rs:2906-2925`): possible double send. Query `EmailSubmission` for the email (pending) before any fallback; if that fails too, report "state unknown" and do nothing.
- **R3 (Medium).** `save_v2` always deletes the legacy `ai-openai-key`/`ai-anthropic-key` slots (`config.rs:931-933`); on a device with Assistant sync paused but key sync on, any AI save deletes a synced key and key sync spreads the deletion. Add the legacy slots only during the actual migration (no `connections` array yet).
- **R4 (Low).** Quit with one uncommitted AI text field skips the guard: flush `pending` before `has_unsaved()` in `quit_asking` and `settings_may_leave` (`settings_view.rs:289`, `composing.rs:2313`).
- **R5 (Low).** Removing the shown account drops its Settings edits before the removal is confirmed (`window.rs:907-910`); cancel keeps the account but loses the edits. Guard first, or drop in `finish_remove_login`.
- **R6 (Low).** A search that leaves a Settings page queues the "was not saved" note and server-row writes but doesn't run them (`settings_view.rs:1409-1415`, also the Enter/Tab branch at 1423): run `take_deferred()` there.
- **R7 (Low).** Mail-list and folder-tree scrollbar capture survives a popup or modal (Ctrl+K mid-drag), and their repeat timers ignore modals (`window.rs:2646`, `2685-2699`, `2740-2748`): call `block(cx)` as `page_scroll.rs` does.

Later, realistic:
- **R8.** Cancel send succeeds but the move back to Drafts fails: misleading "Could not cancel" with no Retry, and the row leaves Scheduled (`scheduled.rs:97-101`, `jmap.rs:2959`). Reword and add Retry.
- **R9.** API-key rows say "Synced" before a sync passphrase exists (`catalog.rs:243-249`, `worker.rs:478`, note at `783`).
- **R10.** Re-entering the same key to re-verify its origin isn't seen as a change by `ai_dirty` (`settings_page.rs:749-752`).
- **R11.** AI `connections` sync as one value (`local.rs:673-681`); edits on two devices before a sync lose one side. Sync or merge by connection id.

Later, unlikely:
- **R12.** Move Undo (Files, folder order, calendar) writes the old state without checking the current one (`files_view.rs:433`, `folder_menu.rs:1170`, `calendar_view.rs:899`).
- **R13.** `kit::end_frame` keeps hovered interaction entries of closed Files/Contacts views (`kit/mod.rs:150`); only Calendar forgets them.
- **R14.** The sign-in card's overflow thumb is painted only, not draggable (`signin.rs:632`).

The archive (docs/ARCHIVE.md) covers shared mailboxes, sharing, invitations, groups, phishing reports, the External chip, mentions, organisation labels and the rest, each as a revertable group; the parity file keeps their rows as `deferred` or `wont-do`. The owner cut the Contacts Schedule action and the server directory browser on 2026-12-03 (N-001, N-002). Messages marked `$phishing` keep their warning and blocked links (G-049).

**The polish gate.** When the lanes the owner wants before polish are merged, the owner checks the final results. On approval, a Fable high review covers polish and design consistency, followed by fix lanes. Open items from the 2026-12-01 design review include small windows (1.7), star state (2.4), the reader's shape between a message and a conversation (2.5), and editor details (2.10).

**After polish:** The macOS and Linux port is merged (builds, release assets, self-update, Keychain and Secret Service, Launch Services handlers, WKWebView and WebKitGTK mail, device sync; see docs/PORTING.md). What remains is checking it on real Mac and Linux desktops (G-007, G-090). The keyless updater passed loopback verification through download, pending approval and withdrawal handling. Actual installation and Hub's quit signal are post-release checks (G-087, G-088). See [RELEASING.md](docs/RELEASING.md). Releases wait for the owner's approval. Printing is cut (G-008, G-010 and G-074).

Cut and not coming back: see docs/FEATURE-CUT.md (plugins, offline and outbox, i18n and time zone, admin writes, delegation and Pro, Files sync and WOPI, pop-out windows, app lock, grant management for mail, calendars and address books, Find a time, tour, list columns and order, tabs and structured cards, RTL, swipe and other mobile-only settings, the reading pane at the bottom). Settings hidden since with a reason in `settings::NOT_APPLICABLE`: Bulwark's web styles, interface layout; focus outline, large targets, visual alerts and the rail account list dropped (owner 2026-12-02). Public file links (the owner's Stalwart fork's file sharing) and file links in mail (G-079) are cut (owner 2026-12-02). Settings link rows to other pages are not built: one home per setting (owner 2026-12-02). Date format region stays (owner 2026-12-02). The archived team features (shared mailboxes, sharing, invitations, groups, templates, phishing reports and the rest) are each one revertable group in docs/ARCHIVE.md; deferred with them: grammar proofreading, Compose button placement, the theme gallery and theme import, Settings and menu text scaling, and checks of the macOS and Linux port on real desktops (the port itself is done, see docs/PORTING.md).

## Schedule (history, superseded 2026-11-25)

Week 0 is the week of 2026-11-23. Estimates are rough and assume one coordinator, one worker and one reviewer running the branch loop (worker edits in a worktree, Opus reviews, the coordinator merges). A phase starts when the one before it in the same track is merged.

**Status at 0.1.0:** Phase 0 items 1, 2, 6, 7 and 8 are merged (privacy hook, mail frame, plugin safety, plugin catalogue, `spec/parity.csv`). Items 3, 4 and 5 are not. The Inno installer, Hub release files and changelog-driven release workflow are in. Not yet done anywhere: the installer has never been run, the updater has never run end to end, there is no LICENSE, and the Hub catalog entry is an open PR.

| Release | Weeks | Contents | Done when |
|---|---|---|---|
| **0.1.1** | 1 | **First: remember the window** (size, position, maximised state, and the monitor it was on; restore on start, fall back to the default when the saved rectangle is off-screen). Then the Gravatar crash (turning `gravatarAvatars` on crashes, and the app then crashes on every start until the pref is reset; the app should also survive a pref that crashes it). Then Phase 0 items 3, 4, 5 (sign-in safety, per-profile credentials, sign-out cleanup). Dependabot alert. LICENSE decision. Hub catalog entry merged. Installer and updater run once by the owner on a VM. | The window reopens where it was; Gravatars can be switched on without a crash; fresh install, sign-in, sign-out, upgrade 0.1.0 to 0.1.1 and uninstall all work on a clean Windows VM; Hub offers the update. |
| **0.2** | 2-4 | Phase 1 (P0 leftovers). Phase 2 (reader safety and mail moves). B1: plugin API v2 design, the `barbican_status` column filled for all 462 catalogue rows. | Every Phase 1 row and every Phase 2 row is `done` in `spec/parity.csv`; PLUGINS.md describes API v2. |
| **0.3** | 5-8 | Phase 3 (server settings and account, settings sync first). B2 manifest, permissions, consent, package format. B3 core host API (storage, settings schema, toast, dialog, fetch). | Barbican's settings follow the account to another PC (its own namespace in Stalwart mailbox metadata), and templates and shared tags are shared with Bulwark; a plugin can be installed, shown a consent dialog and given storage. |
| **0.4** | 9-11 | Phase 4 (Files depth). B4 hooks for mail and composer, send hooks fail closed. B7 first proof: the spam-score plugin ported. | Files rows `done`; the spam-score plugin runs through the public API only. |
| **0.5** | 12-17 | Phase 6 (shell, list, composer, printing, the unwired settings, themes). B5 declarative slots on those screens. B6 `email.*`, `compose.*`, `tabs.*`, `search.*` host calls. | The roughly 40 dead settings are wired or labelled; a plugin adds a reader slot and a list tab. |
| **0.6** | 18-21 | B6 `calendar.*`, `contacts.*`, `files.*`. B7 second proof plugin (slot plus storage) and the porting guide. Phase 7 item 1: offline mode and outbox. | Two ported plugins; outbox sends exactly once in the kill-the-app test. |
| **1.0** | 22-28 | Phase 7 items 2-5 (i18n and time zone, admin writes, delegation and Pro, Files sync and WOPI). Plugin sandbox decision made and recorded. Track C: Linux build and updater rollback marker. | `spec/parity.csv` has no open row except those marked `wont-do` with a reason; clean-VM install, upgrade and uninstall pass; Linux package installs and signs in. |

**Rules that gate every release:**
1. `cargo test` on `main` and `bash tools/test-privacy-check.sh` pass; `python -I tools/parity-check.py` is OK.
2. Every row moved to `done` cites the Bulwark file:line and the Rust call site.
3. The owner runs the installer on a VM before the tag (no installers on the development PC).
4. The changelog has the version section before the tag; the push goes through the privacy hook.

**Parallelism:** track A and track B run side by side, but never two writers on the same files, and only one cargo command at a time on this machine. B4-B6 follow the screens track A has built.

**Decisions needed by week:** LICENSE (week 1); installer decisions from the 0.1.0 handoff (week 1); Linux builds on or off for releases (week 4); plugin distribution format (before 0.3); sandbox (before 1.0).

## Phase 0: foundations (about 1 week, do first) (history, superseded 2026-11-25)

The repository is public, and every later phase builds on these.

1. **Privacy pre-push hook (S).** Adapt `docs/from-csharp/tools/privacy-check.sh`. The patterns stay in the gitignored `.local/`.
2. **Mail frame hardening (S).**
   - Add `base-uri 'none'` to the frame policy.
   - Strip meta refresh.
   - Filter navigation in wry so only `about:srcdoc` loads.
   - Fix the named-element shadowing bug (C# R2-04).
   - Decide on `allow-scripts` for the dark and accessibility scripts. C# D-071 says never; run them from the shell instead.
3. **Sign-in and session safety (S). Done on `v011-signin`.**
   - Follow redirects by hand: credentials go only to same-origin hops, with no switch from https to http (`src/jmap.rs:72`).
   - Stop retry loops after a rejected sign-in.
   - Two instances on one profile must not lose a rotated refresh token.
4. **Credentials (S). Done on `v011-signin`.** Keyring entries named per profile (`BARBICAN_PROFILE`), local persistence for tokens (C# ADR 0008), and dev and automation runs kept away from the real sign-in.
5. **Sign-out cleanup (S).** Remove per-account caches, trusted senders, WebView data and plugin data.
6. **Native plugin safety (S). Done on `p0-plugins`.**
   - User plugins are off until enabled (`enabledPlugins`; the manifest is read from a sidecar `manifest.json`, so nothing is loaded before that).
   - Each hook call runs on a worker thread with a time budget.
   - `compose.check` fails closed.
   - A plugin that fails 3 times in a row is switched off for the session and the user is told.
7. **Plugin catalogue in Rust (S). Done on `p0-plugins`.** (Bulwark's names are our reference vocabulary, not a compatibility promise.)
   - `src/plugin_catalog.rs` (hook, slot and host-API names, kinds, permissions, budgets) is generated by `tools/gen-plugin-catalog.py` from `spec/plugins/*.csv`.
   - `spec/plugins/` has a `rust_call_site` column and a `phase` column.
   - Old hook names are aliases (`email.details` → `onEmailOpen`, `compose.check` → `onBeforeEmailSend`).
8. **Tracking (S).** One parity table, `spec/parity.csv`, built from GAPS.md and the C# `gaps.csv` and `settings.csv`. Each row gets an ID, a Bulwark reference, a status and the Rust call site. GAPS.md stays as the narrative.

## Phase 1: P0 leftovers (about 1 week; all S, specs in the C# decisions) (history, superseded 2026-11-25)

| Item | Spec |
|---|---|
| Apply a counter-proposal; remove a cancelled event from the banner | D-M4-10, Bulwark `lib/calendar-cancellation.ts` |
| All-day strip capped at 3 rows with "show more" | D-M4-08 |
| .ics import asks before keeping the file's alerts | D-M4-09 |
| An event's own alert more than 8 days ahead | D-M4-07 |
| Webcal: block localhost and LAN addresses | D-M4-11 |
| Filters: offer "reject" only when the server lists it | GAPS P1-4 |
| Refetch a truncated body in full; show quota on the Account page | C# G-056, G-057 |
| Re-check `cid:` images in a re-opened draft | GAPS P1-14 |
| Contacts data bugs: the `units` list lost on save; the 29 February birthday | D-M5-A06, D-M5-A07 |
| vCard limits on untrusted files | D-M5-03, D-M5-A03, D-M5-A04 |
| Mailto on Linux | GAPS P0-5 (needs a Linux build); macOS and Linux build and handlers done since 0.5.0 (docs/PORTING.md) |

## Phase 2, track A: reader safety and mail moves (2–3 weeks) (history, superseded 2026-11-25)

- **Per-sender trust (M):** `trustedSenders` and `externalContentPolicy`.
- **External-sender chip (S).**
- **Ask before sending to external recipients (S).**
- **Phishing report (M):** report to the policy address (ARF or forward), move to Junk with `$phishing`, turn the links off. Bulwark has no link-mismatch warning, so we don't add one.
- **BIMI verified badge (M)**, with certificate checks.
- **Trust headers (S):** refuse a forged Authentication-Results header that arrived through submission (C# R3-06).
- **Mail moves:**
  - copy to another account with `Email/copy` (M);
  - export a folder as mbox or .eml (S);
  - decode winmail.dat (S).
- **Reader extras:** retention banner and renaming an attachment (S).

## Phase 3, track A: server settings and account (3–4 weeks) (history, superseded 2026-11-25)

**Settings sync first.** Correction (2026-11-24): Bulwark does not keep its settings on Stalwart. It stores them as an encrypted blob on its own web server (lib/settings-sync.ts, app/api/settings/route.ts). Only templates and shared tags live in JMAP mailbox metadata (lib/jmap/bulwark-metadata.ts, namespace `org.bulwarkmail.*`). Owner decision: Barbican syncs its own settings in mailbox metadata under its own namespace, so they follow the account between PCs but are not shared with Bulwark. Templates and shared tags use Bulwark's namespaces, so those are shared. The C# choice to keep identity order and pinned folders under its own keys is **not** followed.

- **Identities and signatures (M):**
  - create and delete an identity;
  - Bcc;
  - rich signatures with a sanitiser;
  - identity order (`preferredIdentityIds`).
- **Templates (S/M):** editing, rich body, filling placeholders, saving a draft as a template. Done 2026-12-09 (wave2/templates): group P restored, plus 1.22.2's "Save as template…" on a message; formatting kept on insert and quick save in the rich composer (fix/template-rich).
- **Vacation (S/M):**
  - choosing who gets the reply;
  - forwarding while away;
  - keeping mail in the Inbox;
  - an HTML body;
  - templates;
  - blocking out the calendar.
- **Folders (M):**
  - subscribe;
  - roles;
  - icons;
  - count modes;
  - pin;
  - mark the whole tree read;
  - mute notifications per folder.
- **Sharing (M):** folders, calendars and address books, not only Files.
- **Account security (M):**
  - change password;
  - TOTP;
  - app passwords;
  - API keys;
  - encryption at rest.

  Then masked addresses (S) and app lock with session timeout (M).
- **Live updates outside mail, and the notification centre (M):**
  - push and `/changes` for calendars, contacts, files and identities;
  - `ShareNotification` and `CalendarEventNotification`;
  - the bell in the rail.

## Phase 4, track A: Files depth (2 weeks) (history, superseded 2026-11-25)

Port the C# pure-logic parts first (`FileTransfer.Zip`/`Upload`, the `FileNames` rules). Then build:
- an in-app preview of images, text and .eml (no PDF, D-M5-15);
- a details panel;
- a grid and list view, with sort, search and thumbnails;
- an upload conflict dialog that defaults to Keep both;
- zip download;
- a new text file;
- the filename download rules.

## Phase 5, track B: our own plugin system (5–7 weeks, starts after Phase 0) (history, superseded 2026-11-25)

**Decision (2026-11-23):** no Bulwark plugin compatibility and no web or JavaScript plugin runtime. Plugins are native (C ABI, as today, `src/plugins.rs`). Barbican offers comparable hooks, slots and host calls under Bulwark's names where that is sensible, so porting a Bulwark plugin means rewriting its logic, not reinventing its API.

What Bulwark offers, as the reference (`spec/plugins/*.csv`):
- 218 hooks of four kinds: observer, intercept, transform, takeover.
- 58 slots: frame, action and data.
- 186 host methods, about 68 permissions, per-login storage.

What we change: no iframes and no postMessage. A plugin cannot draw its own UI. Instead a slot takes a **declarative description** (rows, buttons, lists, forms as JSON, like the settings schema today) that the host draws in Slint. That keeps plugins simple and the look consistent.

| Step | Work | Size |
|---|---|---|
| B1 API design | For each row of the three catalogue CSVs decide adopt, adapt or skip, and write the result into a `barbican_status` column. Define plugin API v2: JSON over the C ABI, plus a table of host functions given to the plugin at load. Document it in PLUGINS.md. | S/M |
| B2 Manifest, permissions, consent | A manifest (sidecar file, already read by the Phase 0 work) with the permissions the plugin needs. A consent dialog listing them. A hash-pinned record per plugin that starts disabled. Package format: a folder or a ZIP with size, entry-count and path checks. | M |
| B3 Host API, core | Per-login storage with a quota, settings schema, toast and dialog, HTTP fetch limited to origins the manifest declares (every redirect checked, private addresses refused), read access to the account. | M |
| B4 Hooks | Fire the adopted hooks from the Rust event points, area by area, as track A builds each area. Each hook has a time budget. Send hooks fail closed. Send checks run again when a transform changes the recipients. | L (spread out) |
| B5 Declarative slots | Reader, composer, sidebar, calendar, settings and admin slots, rendered from plugin data and filtered by permission. Action slots (menus, toolbars) and data slots (search results, day labels, calendar marks). | L |
| B6 Rest of the host API | `email.*`, `calendar.*`, `contacts.*`, `files.*`, `tabs.*`, `search.*`, `compose.*`, in the order the screens exist. | L |
| B7 Proof | Port the spam-score plugin, and one plugin that uses a slot and storage (for example the proofreading one), as the test of the API. Write a short porting guide from Bulwark's API to ours. | M |

Risk: native plugins run in the app's process with its rights, so enabling one is a trust decision. A later step can add a sandbox (see the open decisions).

## Phase 6, track A: shell, list and composer parity (4–6 weeks) (history, superseded 2026-11-25)

Many of the plugin slots live on these screens.

- **Shell:**
  - pop-out reader and composer windows (M);
  - phone layout and a sidebar that folds to icons (M);
  - sidebar apps (S);
  - protocol open mode (S);
  - the tour (S).
- **Mail list:**
  - category tabs, which are plugin-driven (`tabs.set`);
  - list columns;
  - the hover tag picker;
  - `$pinned`;
  - structured-mail cards: bookings, shipments, pkpass;
  - swipe;
  - `mailLayout` (reading pane right, bottom or off);
  - `toolbarPosition`.
- **Composer:**
  - @mentions;
  - right-to-left blocks;
  - attach from Files;
  - priority;
  - classification label;
  - next and previous proofreading issue (proofreading plugins);
  - an organisation disclaimer.
- **Printing:** conversation, contact and calendar print, plus print settings.
- **The roughly 40 settings that show but are read nowhere (GAPS P2-1):** wire each one, or label it as not yet working (C# D-M6-A03).
- **Themes:**
  - merge the Bulwark palette and tuned contrast tokens from `docs/from-csharp/design/legacy-slint/theme.slint`;
  - then Bulwark's built-in themes;
  - then theme import.

## Phase 7, track A: large areas (L each, ordered by value) (history, superseded 2026-11-25)

1. Offline mode and outbox: send exactly once, keyed by Message-ID. A 5xx response means the outcome is unknown, so never re-send blind.
2. Language (i18n) and a time zone picker.
3. Admin writes: accounts, groups, lists, domains with DKIM and DNS, API keys, OAuth clients, the settings editor, queue retry. None of these are tested against the live server.
4. Delegation and impersonation; the Pro interface; organisation announcements.
5. Files sync, WebDAV and WOPI editing.

## Track C: distribution (alongside, when a release is wanted) (history, superseded 2026-11-25)

- Run CI for the first time: Inno installer, portable zip, .deb, AppImage. The MSI is on hold (built only with the repository variable `BUILD_MSI` = true). `packaging/inno/README.md` and Hub's `docs/COMPLIANCE.md` say what a release must carry; `CHANGELOG.md` drives the notes.
- Run the updater end to end, and add the started-marker rollback (C# ADR 0009).
- A local signed daily channel for the user's own build.
- First Linux compile: WebKitGTK, Secret Service, the portal colour scheme, mailto handling. (Done since 0.5.0 for Linux and macOS: see docs/PORTING.md; real-desktop checks remain.)

---

## Open decisions (history, superseded 2026-11-25)

1. **Plugin sandbox.** Native plugins run with full trust. Is that acceptable, or do we later move to a sandboxed format (for example WebAssembly) with the same API? Not needed to start; the API in B1 should not rule it out.
2. **Plugin distribution.** Loose folders and ZIPs only, or also a signed bundle format and a catalogue of plugins?
3. **JMAP extensions.** Several features use Stalwart-only `x:` extensions (account security, masked addresses). Hide them on other servers, as Bulwark does.

## Polish backlog (from earlier passes) (history, superseded 2026-11-25)

- **Design:**
  - some menus and composer buttons still use Segoe Fluent glyphs;
  - two address books both named "Contacts" cannot be told apart;
  - narrow-window squeeze in the calendar title and the Bento Tags tile;
  - views not yet seen with real data: contact detail, file sizes, invitation chips, the admin Queue.
- **Rich-text editor:** IME not checked with a real IME; the pre-edit text covers the text after the caret.
- **Motion:**
  - inserted and removed list rows, and the selection highlight, do not animate;
  - context panel and hover overlays snap;
  - `Settings::load` and `A11y::load` still run on the UI thread;
  - dashboard chart models are replaced whole;
  - the calendar Tasks view hides the view switcher.
- **Fonts:** side-by-side check of font sizes and weights against Bulwark, done through the hidden automation channel.

## Done (summary) (history, superseded 2026-11-25)

Details are in git history and earlier versions of this file.
- Bento × Nordic design language.
- Native rich-text composer, with spelling, tables and images.
- Motion pass.
- Context menus.
- Parity round 2: recipients, schedule send, autosave, reader actions, invitations, event editor and reminders, mailto, drag and drop, command palette and search, shortcuts, calendar and contacts depth, filters, .eml/.mbox import.
- Unified inbox; accessibility page.
- Sieve extras.
- Tray and toasts on Windows.
- A hardened updater (not yet run end to end).
