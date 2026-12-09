# Mail feature audit: mdmail (main @ c1cea351) vs Bulwark webmail 1.22.2 (489a6eb)

Single owner, own Stalwart accounts. Mail scope only. Read-only audit, 2026-12-09.
Paths: mdmail = `mdmail/src/...`; Bulwark = `bulwark-webmail/...`.
"Present" means the code path is reachable from a menu, button, key or setting. A backend module alone does not count.
Bulwark plugin-provided features (S/MIME, PGP, Translate, category tabs) are left out, because the plugin runtime is cut.
Statuses below were checked in code on both sides. `spec/parity.csv` was only the starting point (it was built against 1.21.2, and 1.21.3, 1.22.0, 1.22.1 and 1.22.2 came after it).

**Admin (correction from the coordinator):** Bulwark's admin area configures the webmail deployment: branding, policy and plugins (`components/admin/org/sections/*`). It has no Stalwart mail-server admin (queue, spam training). mdmail's Admin area goes further than Bulwark here:
- queued messages, DMARC reports and the "Classify a message" spam action: `src/admin.rs:223`, `:301`, `:412`.
- Report spam / Not spam set `$junk` / `$notjunk`, which trains Stalwart: `src/mail.rs:2751`, `src/jmap.rs:1786`. (Checked against Stalwart v1.2.4: adding `$junk` or `$notjunk` with `Email/set`, or removing `$junk`, trains the classifier, `stalwart/crates/jmap/src/email/set.rs:1458-1480@v1.2.4`.)

Bulwark's mail-related org sections (retention, signature, templates, external-mail, team-mailboxes) are organisation or team policy. They are out of scope.

## Table

| Area | Bulwark feature (file) | mdmail status and evidence | 1-user value | Size |
|---|---|---|---|---|
| Folders | Folder tree: create, rename, move, delete, subfolders (`components/layout/mailbox-context-menu.tsx:285,416,426,530`) | **present**: folder menu `ui/window/folder_menu.rs:256-286` | high | – |
| Folders | Mark folder read / mark folder tree read (`mailbox-context-menu.tsx:367,374`) | **present**: `folder_menu.rs:249,252` | med | – |
| Folders | Mark all folders of an account read (`mailbox-context-menu.tsx:276`) | **missing**: there is no account-level entry; `folder_menu.rs:236-237` has only New folder / Manage tags | low | S |
| Folders | Favourites section, "Add to Favourites" with move up/down (1.22.2; `mailbox-context-menu.tsx:382-404`, `lib/favorite-folders.ts`) | **partial**: "Pin folder" (`folder_menu.rs:262`) only sorts the folder first among its siblings (`folders.rs:155-159`). There is no Favourites group at the top and no ordering | med | S |
| Folders | Hide unsubscribed folders, "Hide from sidebar" (1.22.0; `mailbox-context-menu.tsx:456`, `stores/settings-store.ts:1115`) | **partial**: subscribe and unsubscribe exist (`ui/window/folder_settings.rs:39-49`), but unsubscribed folders still show, only dimmed (`mail.rs:274`). No hide option | med | S |
| Folders | "Empty folder…" on user folders (1.21.3; `mailbox-context-menu.tsx:520`) | **missing**: Empty is offered only for Trash/Spam (`folder_menu.rs:280-283`) | med | S |
| Folders | Empty Trash/Spam (`mailbox-context-menu.tsx:510`) | **present**: `folder_menu.rs:281-282` | high | – |
| Folders | Empty Trash of all accounts (`mailbox-context-menu.tsx:310`) | **missing** (grep "empty.*all accounts": none) | low | S |
| Folders | Run rules on a folder / folder rules submenu (1.21.3; `components/email/rules-menu.tsx:1006`) | **missing** from the folder menu (`folder_menu.rs:248-287`). A rule can be applied at save time in the rule editor (`filters_x.rs`, G-108) | med | S |
| Folders | Per-folder notification mute (`mailbox-context-menu.tsx:447`) | **present**: `folder_menu.rs:265` | med | – |
| Folders | Per-account notification mute (`mailbox-context-menu.tsx:223`) | **missing** | low | S |
| Folders | Folder export/import (EML/MBOX) | **present**: `folder_menu.rs:271,278` → `ui/window/mail_transfer.rs:243` | med | – |
| Folders | Folder roles, icons, count modes, subscribe (Settings > Folders) | **present**: G-036/037/038, `ui/window/folder_settings.rs` | low | – |
| Folders | Unified inbox / All mail across accounts (`lib/unified-mailbox.ts`) | **present**: `unified.rs`, `shared_mail.rs` (All mail set, G-066) | high | – |
| List | Threading on/off, date groups, Unread-first inbox with section size | **present**: `mail.rs:91,578,891`, settings `disableThreading`, `groupListByDate`, `mvUnreadSectionSize` | high | – |
| List | Sort order: unread, starred, tag, date, from, subject, size (`lib/message-list-order.ts:12-21`) | **missing (cut)**: newest first only, FEATURE-CUT.md "List as columns; message order" | med | M |
| List | Quick filter tabs All / Unread / Starred (`components/email/mail-list-menus.tsx:20`) | **present**: `ui/window/list_head.rs:10-14` | high | – |
| List | Multi-select (click, Shift, Ctrl+A, x/Space) and bulk bar (archive, delete, read, move, tag, spam) | **present**: `list_head.rs:29-32,212-243`, `shortcuts.rs:334-336` | high | – |
| List | Row hover actions (`components/email/email-hover-actions.tsx`) | **present**: `ui/list.rs:561-576` (`RowAction`), setting `showRowActionButton` | med | – |
| List | Pinned (`$pinned`), verification-code chip, tag chips/tint, attachment chips | **present**: `mail.rs:838`, `list.rs:575`, settings rows | med | – |
| List | Action on a conversation row applies to every message (1.21.3 #460/#1683) | **present**: `ui/window/reading.rs:933-941` `act(..., expand)` with `mail::partial_conversations` | high | – |
| List | Received "High/Low importance" chip in list and reader (1.21.3; `components/email/importance-chip.tsx`) | **missing**: the priority header is read only for drafts (`compose.rs:1059-1068`). `ui/list.rs` and `ui/reader_pane.rs` have no importance display | med | S |
| List | "Draft" marker on a conversation that has a reply draft (1.21.3 #1798) | **partial**: only a draft row itself is marked (`mail.rs:841`, `list.rs:815`). Conversations with a draft are not | low | S |
| List | "Find emails from <sender>" (1.21.3) | **present**: `reading.rs:1397-1400` | med | – |
| List | Density "Regular without avatars" (1.22.0) | appearance; left to the settings agent | – | – |
| Keyboard | j/k, o/Enter, Esc, g-then-folder, r/R/f, s, e, Del/#, u, Shift+I, !, v, l, z, c, /, F5, Ctrl+A, Shift+arrows, ? | **present**: `shortcuts.rs:287-336,397-399` | high | – |
| Keyboard | `n` next unread (`lib/keyboard-shortcuts/mail.ts:10`) | **missing**: `n` is next message in a thread (`shortcuts.rs:308`). `shortcuts.rs:284` lists next unread as left out | med | S |
| Keyboard | Composer: Mod+Shift+Enter schedule, Mod+S save draft, Mod+K link, Mod+Shift+C/B show Cc/Bcc (`mail.ts:47-55`) | **missing**: the only composer keys are Ctrl+Enter, Ctrl+F and Esc (`shortcuts.rs:339-341`). No `Char('s'/'k')` handling in `ui/composer.rs` or `ui/window/composing.rs` | med | S |
| Reader | Sanitised HTML in a web view, dark-mode adaptation (1.21.3 engine) | **present**: `mailview.rs`, `dark_mail.rs`, `email_dark.js`; `emailAlwaysLightMode` at `main.rs:187` | high | – |
| Reader | Remote content policy, per-sender trust banner | **present**: `reading.rs:752` (`images_offers`), `:795` `trustbook::trust_sender`; `main.rs:509-524` | high | – |
| Reader | Server-side remote image proxy (1.22.0) | **n/a**: needs Bulwark's server. Desktop alternative: block remote content | low | – |
| Reader | Sender check: SPF/DKIM/DMARC verdict, "could not be verified" caution, details panel (`components/email/message-details.tsx:54-67,264-304`, `email-viewer.tsx:6028`) | **partial**: `auth.rs` / `trust.rs` compute the verdict, but it is used only to hide "Trust sender" (`main.rs:520`, `trust.rs:168-183`) and to gate one-click unsubscribe (`reader.rs:562`). The user never sees a forged/unverified warning or a details panel | **high** | M |
| Reader | Message details: full To/Cc/Bcc/Reply-To, date, size, list id (`message-details.tsx`, `MessageRecipientsLine`) | **partial**: the header shows From/To/Cc/date only (`ui/reader_pane.rs:135-149`). No Reply-To, no expandable details | med | S |
| Reader | Phishing-marked mail: warning and links off | **present**: G-049; `main.rs:682` (links-off CSS) | med | – |
| Reader | BIMI verified badge | **present**: `reader_pane.rs:369,2052` | low | – |
| Reader | Spam score badge | **present**: `reader_pane.rs:147` (`spam::clean_badge`) | low | – |
| Reader | Attachments: open, save, preview, download all, save to Files, hide inline | **present**: `reading.rs:2006-2010,1476,1463`; settings `mailAttachmentAction`, `hideInlineImageAttachments` | high | – |
| Reader | Rename attachment (`components/email/rename-attachment-dialog.tsx`) | **missing (backend only)**: GAPS.md "Backend with no screen yet" | low | S |
| Reader | Unsubscribe banner (one-click RFC 8058, mailto, web) | **present**: `reader.rs:495-500,555-575` | high | – |
| Reader | Quoted text fold "•••" | **present**: `ui/reader_pane.rs:1409` `fold_html` via `main.rs:446` | med | – |
| Reader | Reading width "About 80 characters" / "Centered" (1.22.2) | **present** (80ch centred): `a11y.rs:163,186`. No separate "Centered" width | low | S |
| Reader | View source, Save as .eml, Forward as attachment, Save to Files | **present**: `reading.rs:1459-1463` | med | – |
| Reader | Print message / conversation (`components/email/message-print.tsx`, `message-actions.ts:367`) | **missing (cut)**: FEATURE-CUT "Printing … Cut all", ARCHIVE group O | med | S |
| Reader | Read receipts: answer a request | **present**: `mdn.rs`, `reader.rs:2` banner | low | – |
| Reader | Truncated body "Load full message"; TNEF winmail.dat | **present**: `reader.rs:577`; `tnef.rs`, `reader.rs:984` | low | – |
| Reader | Expand/collapse conversation, quick reply, reply under message | **present**: `reading.rs:1481-1482`; `reader_pane.rs:1708`; `composing.rs:160` | high | – |
| Reader | Animated image pause/play (1.22.2 fixes) | **partial**: only the `pauseAnimatedImages` accessibility key (`settings.rs:537`). No per-image play | low | S |
| Actions | Reply, Reply all, Forward, Mark read/unread, Star, Pin, Move, Tag, Archive, Spam, Delete (`message-actions.ts:270-345`) | **present**: `reading.rs:1371-1396` (message menu), `:1416-1450` (More) | high | – |
| Actions | Copy to folder in the same account (1.22.1 "Copy to"; `message-actions.ts:335`) | **partial**: "Copy to account" only. `ui/window/copy_account.rs:34-35` skips the message's own account, so there is no copy into another folder of that account | med | S |
| Actions | Delete conversation from the reader (1.22.1; `message-actions.ts:315`) | **partial**: Delete on a conversation row in the list deletes the whole thread (`reading.rs:940`). The reader and More menu have only Delete for the open message (`reading.rs:1396`) | med | S |
| Actions | Restore from Trash to the original folder (`message-actions.ts:304`, `lib/trash-origin.ts`) | **missing**: grep restore/trash_origin finds nothing for mail. Only Undo right after a delete, or Move | med | S |
| Actions | "Move to Inbox" in Archive (`message-actions.ts:308`) | **missing**: Archive (E) in Archive has no reverse; use Move | low | S |
| Actions | Edit as new, for sent mail (1.21.3; `message-actions.ts:280`) | **missing**: grep edit_as_new finds nothing | med | S |
| Actions | Create event from a message (1.22.0; `components/email/use-create-event-from-mail.ts`, `lib/event-from-mail.ts`) | **missing** from the UI. Only the AI assistant tools touch calendar (`assistant/tools/calendar.rs`) | med | S |
| Actions | Save message as template (1.22.2; `components/email/use-save-as-template.ts`) | **missing**: templates archived (ARCHIVE group P) | see Templates | S |
| Actions | Filter from this message / Block sender / Add sender to contacts | **present**: `reading.rs:1469-1473` → `ui/window/reader_actions.rs:1034-1046` | med | – |
| Actions | "Add <sender> to an existing rule" (1.21.3 #1713) | **partial**: quick rules make new rules (`quick_rules.rs`). Nothing adds the sender to an existing rule | low | S |
| Actions | Copy message / conversation link (`message-actions.ts:287`) | **missing**: no mdmail:// deep links | low | M |
| Actions | Scheduled: Reschedule, Cancel and edit, Cancel send | **present**: `schedule.rs:132,153`, `folder_menu.rs:722` | med | – |
| Composer | From identity picker, override name and address, reply from the address it was sent to | **present**: `ui/composer.rs:2621-2692` (`Part::From`, `Override`), `compose.rs:331-341` | high | – |
| Composer | Reply-only identities, "Offer for new mail" off (1.22.0; `lib/reply-only-identities.ts`) | **missing**: no `replyOnlyIdentities` in `src` | low | S |
| Composer | An identity uses another identity's signature (1.22.0; `signatureSources`) | **missing** | low | S |
| Composer | Ask before a reply goes out from another account (1.22.0 #1666) | **missing** (grep: none) | low | S |
| Composer | Recipient chips with autocomplete, Cc/Bcc | **present**: `ui/composer.rs:354-374,1359`, `:1870-1884` | high | – |
| Composer | Draft autosave and reopen | **present**: `composing.rs:252`, `autosave.rs:13` | high | – |
| Composer | Schedule send | **present**: `ui/composer.rs:3012-3014` (`Part::Schedule`), `ui/composer_dialog.rs` | med | – |
| Composer | Undo send (send delay) | **present**: `compose.rs:1676`, `settings.rs:480` | high | – |
| Composer | Attachments: picker, drop from the file manager, attach from Files, attachment reminder | **present**: `ui/composer.rs:3018` (`Attach`, `FromFiles`), `ui/window/file_drop.rs`, `compose.rs:903` | high | – |
| Composer | Paste images / screenshots (`components/email/paste-images.ts`) | **missing in the default composer**: only the rich editor (env-gated, below) has `rte/mod.rs:274`. FEATURE-CUT "Later (after the switch)" | med | M |
| Composer | Rich text: formatting, links, lists, tables, inline images (`components/email/rich-text-editor.tsx`) | **partial, not reachable by default**: `RichBody` exists (`ui/composer_rich.rs`, `ctxmenu.rs:463-533`) but is gated on env `MDMAIL_RICH_COMPOSE=1` (`compose.rs:917`, `ui/composer.rs:166-171`). Users get plain text plus a toolbar for drafts that already have formatting | **high** | L |
| Composer | Format painter (1.22.0), table paste from Excel (1.21.3), link dialog | **missing** (depends on the rich editor) | low | M |
| Composer | Paste as plain text Mod+Shift+V (1.22.1) | **present**: `ctxmenu.rs:459` (plain editor pastes plain anyway) | low | – |
| Composer | Signatures: position, delimiter, new/reply toggles; rich signature editor | **partial**: settings present (`compose.rs:420-426`). Signatures are HTML source with a preview (G-024) | med | S |
| Composer | Priority | **present**: `Part::Priority` `ui/composer.rs:1896`, `jmap.rs:3460` | low | – |
| Composer | Request a read receipt per message (`email-composer.tsx:1237`) | **partial**: only the default setting "Ask for a read receipt" (`settings.rs:1542`, `compose.rs:1668`, `jmap.rs:3458`). No per-message toggle in the composer | low | S |
| Composer | Request delivery notification (DSN) default and toggle (1.22.1; `settings-store.ts:946`) | **missing** | low | S |
| Composer | "File in folder" after send for replies (1.21.3; `components/email/composer-file-in-menu.tsx`) | **missing** | low | S |
| Composer | Archive after replying (1.22.0; `lib/archive-after-reply.ts`, `settings-store.ts:947`) | **missing** | med | S |
| Composer | Mark as read after replying or forwarding (1.21.3; `settings-store.ts:887`, default on) | **missing**: nothing marks the original `$seen` on send. Only opening does (`jmap.rs:1606`) | med | S |
| Composer | Quoted text in replies expanded/collapsed (1.21.3; `settings-store.ts:940`) | **missing**: the quote pill is always collapsed (`ui/composer.rs:1891`) | low | S |
| Composer | Templates: create, edit, insert, placeholders, save draft or message as template (`components/templates/*`) | **missing (archived)**: ARCHIVE group P, `git revert 92cd68b`. Templates are personal, not a team feature. FEATURE-CUT still says "Keep" | **med-high** | M (revert) |
| Composer | Spell check while typing | **present**: `composing.rs:753`, `rte/spell.rs:157`. Grammar deferred | med | – |
| Composer | Send warnings: empty subject, placeholder, attachment | **present**: `compose.rs:892-903` | med | – |
| Composer | mailto: handling, including In-Reply-To (1.21.3) | **present** (mailto: handling, `mailto.rs`, `protocol_links.rs`). In-Reply-To pass-through not verified | low | – |
| Search | Operators from:, to:, subject:, has:attachment, is:unread/read/starred, before:, after:, in:, account: | **present**: `gsearch.rs:151-171` | high | – |
| Search | body:, size (min/max KB), is:untagged / "No tags" (1.21.3) (`lib/jmap/search-utils.ts:1-19`) | **missing**: not in `gsearch.rs:151-171` | low | S |
| Search | Advanced filter panel: from, to, subject, body, dates, unread, starred, attachment, size, untagged (`components/search/search-filter-panel.tsx`) | **partial**: the panel has from, words, after, read, starred, attachment (`ui/window/searching.rs:165-171`). No to, subject, before, size or untagged controls | med | S |
| Search | Saved searches: save, rename, update, delete, synced per account (1.22.2; `search-utils.ts:34`, `settings-store.ts:1136`) | **missing**: no `savedSearches` in `src` | **med-high** | M |
| Search | Recent searches, suggestions, chips, snippets, Search everything (Ctrl+K) | **present**: `searching.rs:1-60`, `search_history.rs`, `ui/window/overlays.rs:132` | high | – |
| Tags | Create, rename, colour, delete, nested, tag via menu/bulk/hover, drop mail on a tag | **present**: `folder_menu.rs:292-294`, `reading.rs:1564-1567`, `dnd.rs:26-31`, setting `nestedTags` | high | – |
| Tags | "Sort A–Z" once (1.21.3) | **missing** (grep: none) | low | S |
| Notifications | Desktop new-mail notification with Archive / Mark read / Delete, sound, DND, inbox-only, all-accounts badge | **present**: `notify.rs:350-365`, `app.rs:426-463` | high | – |
| Notifications | Notification centre; an entry opens its target, dismiss (1.22.2) | **present**: `ui/window/centre.rs:211-261` | med | – |
| Notifications | OS notification closes when the message is read in the app (1.22.2 #1930; `lib/notifications/shown.ts`) | **missing** (no retract path in `notify.rs`) | low | S |
| Notifications | Non-active logins notify | **partial**: GAPS "Check": only the active login notifies | med | S |
| Sync | Push updates (EventSource/WebSocket) and local list/body cache | **present**: `livesync.rs`, `listcache.rs`, `bodycache.rs` | high | – |
| Sync | Offline mode and outbox (`lib/offline`, `lib/outgoing`) | **missing (cut)**: FEATURE-CUT | med | L |
| DnD | Mail to folder or tag, folder reorder and reparent, files into the composer | **present**: `dnd.rs:26-31`, `folder_menu.rs:1147`, `ui/window/file_drop.rs:102` | high | – |
| DnD | A collapsed folder opens when a drag hovers on it (1.22.2 #1952) | **missing**: `folder_menu.rs:1147` expands only after a drop "inside" | low | S |
| DnD | Drag mail or attachments out to the file manager | **missing (Later)**: FEATURE-CUT "Dragging files out … L8" | low | L |
| Ctx menus | List and reader message menu, folder menu, tag menu, attachment menu, composer edit menu, body link menu | **present**: `reading.rs:1361-1410`, `folder_menu.rs:236-294`, `reading.rs:2006`, `ctxmenu.rs:444-489`, `ui/window/body_ctx.rs:186-209` | high | – |
| Ctx menus | Address context menu: copy, compose to, add to contacts, search (`components/email/address-context-menu.tsx`) | **partial**: only "Find emails from" and "Add sender to contacts" for the sender (`reading.rs:1400,1473`). No per-address menu on To/Cc | low | S |
| Team (archived) | Shared mailboxes, team notes/assign, external-sender chip and warnings, phishing reports, @mentions, invitations in mail | **archived** (ARCHIVE A, D, H, I, J). For one person, the useful ones are **invitations in mail (D: accept or decline an invitation from your own mail)** and possibly the **external recipient warning (H)** | D: med | M (revert) |

## Top 15 gaps (ranked by value to one user, then cost)

1. **Rich composer not reachable by default** (L): it is behind `MDMAIL_RICH_COMPOSE=1` (`compose.rs:917`). No formatting, links or pasted screenshots in normal use. Already ROADMAP #1.
2. **Sender check is not shown** (M): there is no warning when the From is forged or unverified, and no SPF/DKIM/DMARC details panel. The verdict is already computed in `auth.rs` / `trust.rs`, so only the UI is missing.
3. **Templates** (M, mostly a revert of 92cd68b): a personal feature archived together with the team features. Includes Bulwark 1.22.2's "Save as template".
4. **Saved searches** (M), new in 1.22.2.
5. **Mark as read after replying / forwarding** (S). This is Bulwark's default behaviour; replying leaves the message unread if it was never opened as read.
6. **Restore from Trash to the original folder** (S), plus "Move to Inbox" from Archive (S).
7. **Edit as new** for sent mail (S).
8. **Composer shortcuts** (S): Ctrl+S save draft, Ctrl+Shift+Enter schedule, Ctrl+K link, Ctrl+Shift+C/B, and `n` next unread.
9. **Folder menu** (S each): "Empty folder…" on user folders and "Run rules" on a folder.
10. **Copy to a folder in the same account** (S); `copy_account.rs:34-35` leaves the message's own account out.
11. **Favourites section and hiding unsubscribed folders** (S): Pin only sorts, and unsubscribed folders only dim.
12. **Search filter panel and syntax** (S): to, subject, before, body:, size and untagged are missing from the panel or the parser.
13. **Archive after replying** (S), with "File in folder" after send (S).
14. **Create event from a message** (S).
15. **Importance shown on received mail** (S), plus fuller message details (Reply-To, all recipients) (S).

Next after these: delete conversation from the reader, per-message read-receipt and DSN toggles, notification retract on read, tag Sort A–Z, auto-expand on drag hover.

## parity.csv rows marked done that are wrong, stale or not fully reachable

- **G-039 (Folders: pin, done)**: stale against 1.22.2. Bulwark now has a Favourites section with ordering. mdmail's pin only sorts the folder first among its siblings (`folders.rs:155-159`). Treat as partial.
- **G-036 (subscribe/unsubscribe, done)**: unsubscribed folders stay in the sidebar, dimmed (`mail.rs:274`). Bulwark 1.22.0 hides them. Partial against current Bulwark.
- **G-104 (search quality, done)**: the filter panel lacks to, subject, before, size and untagged (`searching.rs:165-171`), and saved searches (1.22.2) are missing. Partial against current Bulwark.
- **G-105 (keyboard shortcuts for every app, done)**: composer Ctrl+S, Ctrl+K, Ctrl+Shift+Enter, Ctrl+Shift+C/B and `n` next unread are not bound. `shortcuts.rs:284` says so itself.
- **G-097 (reader actions incl. read receipts, done)**: answering receipts works, but there is no per-message "request receipt" in the composer. Only the default setting `settings.rs:1542` exists.
- **G-048 (copy to another account, done)**: what the row claims is true. Bulwark 1.22.1's same-account "Copy to" folder is not covered; needs a new row.
- **Stale call-site line numbers.** The features exist, but these cited lines now point at unrelated code:
  - G-053: `reading.rs:375`; the real path is `reading.rs:752,795`.
  - G-097: `reading.rs:1176,1338,536`.
  - N-007: `reading.rs:1187,1346` and `reader_actions.rs:1088`.
  - G-039 / G-041: `folder_menu.rs:306,310`; the real entries are `:262,265`.
  - G-102: `folder_menu.rs:852`.
  - G-095: `composing.rs:1198`.
  - G-104: `searching.rs:719`.
  - G-105: `overlays.rs:392`.
  - G-073: `list.rs:853,906`; the real code is `list.rs:561-576`.
- **Correctly not done, listed for completeness:**
  - N-004 / G-058 (rich composer) is env-gated and not user-reachable, so it is rightly partial.
  - Templates G-032..035 are "deferred (group P)" in parity.csv, but `docs/FEATURE-CUT.md` still says "Templates … Keep both". The two documents disagree and the owner should settle it.
- **No row exists yet for these post-1.21.2 Bulwark mail features:**
  - Edit as new, Create event from mail, Delete conversation, Copy to folder.
  - Favourites, Hide unsubscribed, Empty folder, Run rules on folder.
  - Saved searches, is:untagged, tag Sort A–Z.
  - Mark read on reply, Archive after reply, File in folder, Quoted text in replies, DSN default.
  - Reply-only identities, signature sources, cross-account reply confirm.
  - Importance chip, conversation draft marker.
  - Notification retract on read, drag-hover expand.

All S-* settings rows marked done in the mail areas were checked: each key is read outside `settings.rs` (scripted grep). None is a dead setting.
