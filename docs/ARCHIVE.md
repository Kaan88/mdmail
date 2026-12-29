# Team and organisation features archive

mdmail serves one person using their own Stalwart accounts. The local tag `archive/team-features-2026-12-04` points to `4f58f5c`, the starting point for this archive. Each group has its own removal commit. Apply that commit’s inverse and reconcile any overlap with later changes (see Restoring one group). The archive issued no changes to existing server records.

## Archived groups

### A. Shared mailboxes

Remove shared account discovery, the shared sidebar and visibility and sort controls from `src/shared_mail.rs`, `src/unified.rs` and `src/ui/window/shared_mail_view.rs`. Keep All inboxes and All mail selection across the user’s logins.

Parity rows: `G-061-A`, `G-066-A`, `S-showSharedMailAccounts`, `S-compactSharedMailboxes`, `S-includeGroupInUnified`. Restore with `git revert e18a312`.

### B. Shared calendars and address books

Limit app and Assistant calendar and contact targets to personal accounts in `src/calendar.rs`, `src/contacts.rs` and `src/assistant/tools/records.rs`. Remove the shared calendar section.

Parity rows: `G-065-B`. Restore with `git revert eaef48d`. Keep `Client::personal_account_for` in `src/jmap.rs` when restoring B by itself. Group C uses it to keep Files on the personal account.

### C. File sharing

Remove listing and editing `shareWith`, share destinations and badges from `src/files.rs`, `src/files_view.rs` and the Files pages. Keep personal Files, transfers, preview and details.

Parity rows: `G-014-C`, `G-043-C`. Restore with `git revert 79c01f3`.

### D. Meeting invitations (restored 2026-12-09)

Restored on the owner's request with `git revert 9246149`, reconciled with later edits. Only answers, saves by an organiser with guests, and series splits send scheduling mail; Stalwart treats a missing `sendSchedulingMessages` as false. The phishing parts of the old reader code belong to group I and stay archived.

Parity rows: `G-001`, `G-002`, `G-098`, `G-099-D`, `S-calendarInvitationParsingEnabled`, `S-keyless-050`.

### E. Server change notices

Stop fetching and acknowledging ShareNotification and CalendarEventNotification in `src/notices.rs`, `src/app.rs` and the notification centre. Keep local notices and their per-login history.

Parity rows: `G-045-E`. Restore with `git revert b224da3`.

### F. Contact groups and mailing lists

Hide group cards, remove contact group writes, group address suggestions and the Assistant’s list tools in `src/contacts.rs`, `src/contacts_x.rs`, `src/ui/window/contacts_view.rs` and `src/assistant/tools/contacts.rs`.

Parity rows: `AI-M08-F`. Restore with `git revert 22f9862`.

### G. Organisation classification labels

Remove the composer picker in `src/ui/composer.rs` and its action in `src/ui/window/composing.rs`. Keep priority and previously stored draft label data.

Parity rows: `G-077-G`. Restore with `git revert ab221ac`.

### H. External sender and recipient warnings

Remove the reader’s External chip and the send confirmation for external recipients in `src/ui/senders.rs`, `src/compose.rs` and the Settings schema.

Parity rows: `G-051`, `G-054`, `S-externalSenderLabel`. Restore with `git revert 6c97b61`.

### I. Outbound phishing reports

Remove the report address and format, report menus and submission and undo flows. Delete `src/phish.rs` and `src/phishflow.rs`. Keep the reader warning and link blocking for messages marked `$phishing`.

Group I archives only `G-050`. The owner confirmed that `G-049` stays active. Messages marked `$phishing` show a warning and block links. Restore with `git revert 3df20f3`.

### J. Composer @mentions

Remove insertion and recipient addition from body @mentions in `src/ui/composer.rs` and `src/ui/window/composing.rs`. Keep recipient autocomplete and smart compose.

Parity rows: `G-063`, `G-075`, `S-recipientMentionsEnabled`, `S-mentionAddsRecipientTo`. Restore with `git revert f943ded`.

### K. Out-of-office calendar blocks

Remove the calendar block control and event synchronisation from `src/server_settings.rs` and `src/vacation.rs`. Keep auto-reply templates, forwarding and serialised filter writes. Existing server events stay.

Parity rows: `G-022`. Restore with `git revert 72cd72e`.

### L. Push relay URL

Remove the relay setting from the Settings schema. The live push transport and local-only compatibility deny entry stay.

Parity rows: `G-059-L`, `S-pushRelayUrl`. Restore with `git revert cd0031d`.

### M. Fine text spacing

Remove the four knobs from Accessibility, `src/a11y.rs` and reader styles. Rendering uses the default spacing.

Parity rows: `S-letterSpacing`, `S-wordSpacing`, `S-paragraphSpacing`, `S-lineSpacing`. Restore with `git revert 6e28824`.

### N. Colour-blind palette and contrast

Remove the custom palette and contrast controls from Accessibility and `src/a11y.rs`. Keep Windows high contrast and the existing mail rendering override.

Parity rows: `S-colorBlindPalette`, `S-contrast`. Restore with `git revert cf858ed`.

### O. Printing leftovers

Remove the unused Windows printing dependency feature from `Cargo.toml`. Older printed-mail cache files still qualify for sign-out cleanup.

Parity rows: `G-008`, `G-010`, `G-065-O`, `G-074`. Restore with `git revert 6dcfc9b`.

### P. Email templates

Remove template create, edit, insert, fill and save-from-draft in `src/server_settings.rs`, `src/ui/composer_dialog.rs` and `src/ui/window/composing.rs`. Delete `src/templates.rs` and `src/tplflow.rs`. Preserve server metadata, signature HTML cleaning and the general placeholder warning.

Parity rows: `G-032`, `G-033`, `G-034`, `G-035`. Restore with `git revert 92cd68b`.

**Restored 2026-12-09** with the owner's agreement, reconciled by hand. Save as template on a message was added [G-111].

### Q. Contact activity and related people

Remove the mail and events timeline, related links, chooser and new-contact shortcut. Delete the activity modules and the cold Calendar preview route. Existing relationships stay visible as static contact data. Ordinary contact saves omit `relatedTo`, and vCard conversion still carries it.

Parity rows: `G-011`. Restore with `git revert 56d4c71`.

### R. Contacts directory

Remove the server directory browser (owner, 2026-12-07). It was never connected, so no user ever saw it: the capability check, `load_directory` (`Principal/query` and `Principal/get`), the `directory:` filter and `directory_detail`, in `src/contacts_x.rs` and `src/contacts.rs`.

Parity rows: `N-002`, `S-showContactsDirectory`. The code is in `b726ca48` (`git show b726ca48:src/contacts_x.rs`); the removal is the commit "Remove the Contacts Directory entry". Bringing it back also needs the missing connections: set the capability when contacts load, add a sidebar row for it in `src/ui/contacts_page.rs`, load the list off the UI thread, show `dir:ID` rows with "Add to contacts", and restore the live check in `src/reader_live_tests.rs`.

## Restoring one group

Expect conflicts: the code has changed since every one of these commits. Revert on a branch, keep `main`'s version where the two disagree about something else, and run the tests. D and P were restored this way.

## Safety and compatibility retained

- Settings imports ignore unknown retired keys. A settings sync rewrite preserves bounded opaque values from the fetched blob for the same login. Local/private deny rules still apply, including the retired report address and push relay URL. The prerequisite is `c9c1bff`.

- Shared-mail identity, routing and ACL checks stay for old rows, pending operations and generic folder rights. Calendar/Files identity checks, namespacing and LoginId-scoped shared calendar colour cleanup stay for legacy values.

- Calendar records retain imported participant and recurrence data. Some dormant guest state remains in the editor. Low-level access checks stay for legacy event identifiers.

- Old contact group panels and group recipient parsing remain for compatibility with saved contact/draft structures. No normal Contacts, composer or Assistant entry point reads or edits groups.

- Existing draft classification and recipient snapshots stay in the draft/recovery and retry paths. The rich editor engine, formatted drafts and signature editor stay in the plan.

- The owner retained the warning and link blocking for messages marked as phishing. The archive covers outbound reporting.

- The Assistant’s raw JMAP tool stays read-only. The Accounts lane’s LoginId storage and refresh guards remain in use.

## Deferred planning

Grammar checking, another place for the Compose button, the theme gallery and imported themes, text scaling in Settings and menus, and app-wide screen reader support are deferred. Their rows are in `spec/parity.csv`.
