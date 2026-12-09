# Team and organisation features archive

mdmail serves one person using their own Stalwart accounts. The local tag `archive/team-features-2026-12-04` points to `4f58f5c`, the starting point for this archive. Each group has its own removal commit. Apply that commit’s inverse and reconcile any overlap with later changes. The archive issued no changes to existing server records.

## Archived groups

### A. Shared mailboxes

Remove shared account discovery, the shared sidebar and visibility and sort controls from `src/shared_mail.rs`, `src/unified.rs` and `src/ui/window/shared_mail_view.rs`. Keep All inboxes and All mail selection across the user’s logins.

Parity rows: `G-061-A`, `G-066-A`, `S-showSharedMailAccounts`, `S-compactSharedMailboxes`, `S-includeGroupInUnified`. Restore with `git revert e18a312` and reconcile later edits in the affected files.

### B. Shared calendars and address books

Limit app and Assistant calendar and contact targets to personal accounts in `src/calendar.rs`, `src/contacts.rs` and `src/assistant/tools/records.rs`. Remove the shared calendar section.

Parity rows: `G-065-B`. Restore with `git revert eaef48d` and reconcile later edits in the affected files. Keep `Client::personal_account_for` in `src/jmap.rs` when restoring B by itself. Group C uses it to keep Files on the personal account.

### C. File sharing

Remove listing and editing `shareWith`, share destinations and badges from `src/files.rs`, `src/files_view.rs` and the Files pages. Keep personal Files, transfers, preview and details.

Parity rows: `G-014-C`, `G-043-C`. Restore with `git revert 79c01f3` and reconcile later edits in the affected files.

### D. Meeting invitations (restored 2026-12-09)

Restored on the owner's request with `git revert 9246149`, reconciled with later edits (branch `wave2/invitations`). The reader's invitation banner, Accept, Maybe and Decline in the calendar, the editor's guests and `src/invite.rs` are back, and the `calendarInvitationParsingEnabled` switch is in Settings > Calendar again. The JMAP transport no longer forces `sendSchedulingMessages: false`; Stalwart treats a missing value as false, so only answers, saves by an organizer with guests and series splits send scheduling mail. Events with a foreign organizer keep their organizer and participants on save and move. The phishing parts of the old reader code belong to group I and stay archived.

Parity rows: `G-001`, `G-002`, `G-098`, `G-099-D`, `S-calendarInvitationParsingEnabled`, `S-keyless-050`.

### E. Server change notices

Stop fetching and acknowledging ShareNotification and CalendarEventNotification in `src/notices.rs`, `src/app.rs` and the notification centre. Keep local notices and their per-login history.

Parity rows: `G-045-E`. Restore with `git revert b224da3` and reconcile later edits in the affected files.

### F. Contact groups and mailing lists

Hide group cards, remove contact group writes, group address suggestions and the Assistant’s list tools in `src/contacts.rs`, `src/contacts_x.rs`, `src/ui/window/contacts_view.rs` and `src/assistant/tools/contacts.rs`.

Parity rows: `AI-M08-F`. Restore with `git revert 22f9862` and reconcile later edits in the affected files.

### G. Organisation classification labels

Remove the composer picker in `src/ui/composer.rs` and its action in `src/ui/window/composing.rs`. Keep priority and previously stored draft label data.

Parity rows: `G-077-G`. Restore with `git revert ab221ac` and reconcile later edits in the affected files.

### H. External sender and recipient warnings

Remove the reader’s External chip and the send confirmation for external recipients in `src/ui/senders.rs`, `src/compose.rs` and the Settings schema.

Parity rows: `G-051`, `G-054`, `S-externalSenderLabel`. Restore with `git revert 6c97b61` and reconcile later edits in the affected files.

### I. Outbound phishing reports

Remove the report address and format, report menus and submission and undo flows. Delete `src/phish.rs` and `src/phishflow.rs`. Keep the reader warning and link blocking for messages marked `$phishing`.

Group I archives only `G-050`. The owner confirmed that `G-049` stays active. Messages marked `$phishing` show a warning and block links. Restore with `git revert 3df20f3` and reconcile later edits in the affected files.

### J. Composer @mentions

Remove insertion and recipient addition from body @mentions in `src/ui/composer.rs` and `src/ui/window/composing.rs`. Keep recipient autocomplete and smart compose.

Parity rows: `G-063`, `G-075`, `S-recipientMentionsEnabled`, `S-mentionAddsRecipientTo`. Restore with `git revert f943ded` and reconcile later edits in the affected files.

### K. Out-of-office calendar blocks

Remove the calendar block control and event synchronisation from `src/server_settings.rs` and `src/vacation.rs`. Keep auto-reply templates, forwarding and serialised filter writes. Existing server events stay.

Parity rows: `G-022`. Restore with `git revert 72cd72e` and reconcile later edits in the affected files.

### L. Push relay URL

Remove the relay setting from the Settings schema. The live push transport and local-only compatibility deny entry stay.

Parity rows: `G-059-L`, `S-pushRelayUrl`. Restore with `git revert cd0031d` and reconcile later edits in the affected files.

### M. Fine text spacing

Remove the four knobs from Accessibility, `src/a11y.rs` and reader styles. Rendering uses the default spacing.

Parity rows: `S-letterSpacing`, `S-wordSpacing`, `S-paragraphSpacing`, `S-lineSpacing`. Restore with `git revert 6e28824` and reconcile later edits in the affected files.

### N. Colour-blind palette and contrast

Remove the custom palette and contrast controls from Accessibility and `src/a11y.rs`. Keep Windows high contrast and the existing mail rendering override.

Parity rows: `S-colorBlindPalette`, `S-contrast`. Restore with `git revert cf858ed` and reconcile later edits in the affected files.

### O. Printing leftovers

Remove the unused Windows printing dependency feature from `Cargo.toml`. Older printed-mail cache files still qualify for sign-out cleanup.

Parity rows: `G-008`, `G-010`, `G-065-O`, `G-074`. Restore with `git revert 6dcfc9b` and reconcile later edits in the affected files.

### P. Email templates

Remove template create, edit, insert, fill and save-from-draft in `src/server_settings.rs`, `src/ui/composer_dialog.rs` and `src/ui/window/composing.rs`. Delete `src/templates.rs` and `src/tplflow.rs`. Preserve server metadata, signature HTML cleaning and the general placeholder warning.

Parity rows: `G-032`, `G-033`, `G-034`, `G-035`. Restore with `git revert 92cd68b` and reconcile later edits in the affected files.

**Restored 2026-12-09** (branch `wave2/templates`, owner: yes). The revert needed hand reconciliation in `composer_dialog.rs` (the dialog is now the builder's, so the template pages are kinds of the same `Dialog`), `settings_sync.rs` and `identities.rs` (kept main's versions, the signature cleaning no longer depends on `templates.rs`), `server_settings.rs` and `reader_live_tests.rs`. Bulwark 1.22.2's "Save as template" on a message was added on top (`G-111`). Follow-up 2026-12-09 (`fix/template-rich`): in the rich composer a template's HTML body goes in at the caret as formatted blocks (placeholder values HTML-escaped, cleaned through `clean_html`), and the quick save from the composer stores the HTML body (quoted original left out); in plain-text mode both stay plain text.

### Q. Contact activity and related people

Remove the mail and events timeline, related links, chooser and new-contact shortcut. Delete the activity modules and the cold Calendar preview route. Existing relationships stay visible as static contact data. Ordinary contact saves omit `relatedTo`, and vCard conversion still carries it.

Parity rows: `G-011`. Restore with `git revert 56d4c71` and reconcile later edits in the affected files.

### R. Contacts directory

Remove the server directory browser's code (owner, 2026-12-07; N-002 is cut). It was never wired, so no user ever saw it. `set_has_principals` had no caller and nothing read `Fetched.has_principals`, so `directory_enabled()` was always false and the "Directory" row in `nav_rows` never appeared. `src/ui/contacts_page.rs` (the sidebar build, around lines 323-346) has no `"directory"` arm, `set_filter("directory:")` was never called, and nothing called `load_directory` or `set_directory`, so the directory list was always empty. Nothing in the editor, composer or Assistant used it either.

Deleted, from `src/contacts_x.rs`: the capability check (`directory_enabled`, `set_has_principals`), `fetch_directory` and `load_directory` (`Principal/query` with `Principal/get`, falling back to `Principal/get` without ids when the server refuses the query), `set_directory`, `directory` and `directory_loaded`, `principal_card`, `principal_subtitle`, `directory_entry` and `add_from_directory`, and the state that held the list. From `src/contacts.rs`: `Fetched.has_principals` (set from `c.has("urn:ietf:params:jmap:principals")`), the `directory` row in `nav_rows`, the `directory:` filter in `contact_rows` and `in_filter_x` (rows with ids `dir:ID`), and `directory_detail`. From `src/reader_live_tests.rs`: the `load_directory` call, a live `Principal/query` check in the Stalwart parity test that no longer runs. The old `showContactsDirectory` switch (default on, read by `directory_enabled`) was removed earlier with the other dead settings; a saved value is ignored.

Parity rows: `N-002`, `S-showContactsDirectory`. The code as it was is in `b726ca48` (`git show b726ca48:src/contacts_x.rs`). The removal is the commit titled "Remove the Contacts Directory entry". Reverting it brings back the code, but the feature was never finished, so it still has to be wired:

1. Call `contacts_x::set_has_principals` with the fetched `Fetched.has_principals` on the UI thread when a contacts load lands.
2. Add a `"directory"` arm to the sidebar build in `src/ui/contacts_page.rs` (a `Side::Row` with filter `directory:`), and handle selecting it in `open_side` and `side_selected`.
3. Call `load_directory` off the UI thread and `set_directory` on it (once, when `directory_loaded()` is false).
4. Handle `dir:ID` rows: show `directory_detail` (or `principal_card` and `principal_subtitle`) in the detail pane, and wire an "Add to contacts" action to `add_from_directory`.
5. Optionally put the `showContactsDirectory` toggle back: a row in `ui/settings-schema.json` (Contacts, after "Sort by last name"), remove it from `settings::REMOVED_KEYS`, and make `directory_enabled()` read it again (default on). Without it the directory shows whenever the server has the capability.
6. Restore the live `Principal/query` check in `reader_live_tests.rs`.

## Restoring one group

A three-way simulation after merging main at `ca55834` found that C, K, L, N and P revert without a textual conflict. Main added new conflict paths for E, J and Q. B, D and G already conflicted in files that main also changed. I now also conflicts in the parity file, where the owner confirmed G-049 stays active.

| Group | Files that need reconciliation | Conflict files also changed by main |
| --- | --- | --- |
| A | `spec/parity.csv`, `src/app.rs` | — |
| B | `src/contacts_x/activity.rs`, `src/ui/window/calendar_view.rs` | `src/ui/window/calendar_view.rs` |
| D | `docs/mockups/index.html`, `src/reader.rs`, `src/ui/window/reading.rs` | `src/reader.rs`, `src/ui/window/reading.rs` |
| E | `src/livesync.rs`, `src/ui/timers.rs`, `src/ui/window.rs` | `src/ui/timers.rs`, `src/ui/window.rs` |
| F | `docs/mockups/contacts-list-detail.html`, `docs/mockups/index.html` | — |
| G | `spec/parity.csv`, `src/ui/window/composing.rs` | `src/ui/window/composing.rs` |
| H | `spec/parity.csv` | — |
| I | `spec/parity.csv` | — |
| J | `src/ui/window.rs`, `src/ui/window/composing.rs` | `src/ui/window.rs`, `src/ui/window/composing.rs` |
| M | `src/a11y.rs`, `src/settings.rs` | — |
| O | `spec/parity.csv` | — |
| Q | `src/ui/contacts_page/editor.rs` | `src/ui/contacts_page/editor.rs` |

## Safety and compatibility retained

- Settings imports ignore unknown retired keys. A settings sync rewrite preserves bounded opaque values from the fetched blob for the same login. Local/private deny rules still apply, including the retired report address and push relay URL. The prerequisite is `c9c1bff`.

- Shared-mail identity, routing and ACL checks stay for old rows, pending operations and generic folder rights. Calendar/Files identity checks, namespacing and LoginId-scoped shared calendar colour cleanup stay for legacy values.

- Calendar records retain imported participant and recurrence data. Some dormant guest state remains in the editor. Low-level access checks stay for legacy event identifiers.

- Old contact group panels and group recipient parsing remain for compatibility with saved contact/draft structures. No normal Contacts, composer or Assistant entry point reads or edits groups.

- Existing draft classification and recipient snapshots stay in the draft/recovery and retry paths. The rich editor engine, formatted drafts and signature editor stay in the plan.

- The owner retained the warning and link blocking for messages marked as phishing. The archive covers outbound reporting.

- The Assistant’s raw JMAP tool stays read-only. The Accounts lane’s LoginId storage and refresh guards remain in use.

## Deferred planning

Grammar, alternative Compose button placement, the theme gallery and custom theme import, Settings and menu text scaling, release and updater verification, Linux desktop verification and app-wide screen-reader support are deferred. The parity file preserves the rows for related features already implemented.
