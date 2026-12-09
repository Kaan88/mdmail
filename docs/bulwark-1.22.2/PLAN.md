# Bulwark 1.22.2 audit and Settings plan (2026-12-09)

mdmail at `c1cea351` was compared with Bulwark webmail 1.22.2 (`489a6eb`), for one person using
their own Stalwart accounts. The team features archived in [ARCHIVE.md](../ARCHIVE.md) are out of
scope. Admin is in scope. The detail, with file:line on both sides, is in:

- [audit-mail.md](audit-mail.md): mail (list, reader, composer, search, tags, notifications);
- [audit-other.md](audit-other.md): masked addresses, calendar, contacts, files, account and
  security, rules, the rest, and Admin;
- [settings-plan.md](settings-plan.md): Bulwark's Settings layout, every mdmail setting mapped to
  its new page, and the lanes.

`spec/parity.csv` was built against 1.21.2. Both audits list rows marked done that are partial,
wrongly worded or cite drifted line numbers, and about 25 features that have no row yet. Fix the
table in wave 1.

## Masked addresses (the owner's report)

Not an Enterprise gate: Stalwart dropped MaskedEmail from its Enterprise-only objects in v1.1.1
(2026-11-16), and the owner's server is Enterprise anyway. (The first audit read a source checkout
from 2026-11-10 and got this wrong. All Stalwart claims were re-checked against v1.2.4; see the top
of audit-other.md.)

mdmail detects them exactly as Bulwark does: the section shows only when the session lists
`urn:stalwart:jmap` (or the Inbuxa capability) in the account's `accountCapabilities`
(`src/masked.rs:52`, `src/server_settings.rs:531`). Without it the section is hidden with no word.

On v1.2.4, `urn:stalwart:jmap` needs no permission or role:
- password and app-password sessions always get it on the user's own account;
- OAuth sessions get it only with the security, settings or full scope
  (`stalwart/crates/jmap/src/api/session.rs:223-236@v1.2.4`).

`x:MaskedEmail/query` then needs `sysMaskedEmailQuery`. That permission is in the default user role,
and under OAuth only the `settings` scope grants it. A missing permission answers `forbidden`, and
mdmail then *shows* the section with "Not allowed", so it cannot explain a hidden section.
`STALWART_UPDATE_ROLE_PERMISSIONS` never touches these permissions: they predate v1.0.0.

Causes, most likely first:
1. A browser (OAuth) sign-in whose token lacks the Stalwart scopes: an old session, a sign-in that
   fell back to "without them", or an external SSO provider. Account security would be missing too.
2. The server does not actually run v1.1.1 or later code and has no active licence. Account security
   would still show.
3. The account is not the user's own.

To confirm (read-only), with the same credential:
- read `accounts.<id>.accountCapabilities` in `/.well-known/jmap`;
- send one `x:MaskedEmail/query`. A list means the hiding is mdmail's; "Enterprise edition" means
  cause 2; "You are not authorized" means a permission;
- compare a fresh browser sign-in (0.9.0 asks for the scopes) with an app-password sign-in.

Detail in audit-other.md section 1.

Fix (S), whatever the cause: never hide silently. Say why the section is missing (no capability,
sign in again to allow it, refused by the server), gate the composer's "New masked address…" and the
search hits the same way, and add Bulwark 1.22.0's domain picker (#1703; v1.2.4 accepts
`emailDomain`).

## Wave 1: things that are wrong today (S each)

Status (branch fix/plan-wave1): items 2, 3, 4, 6 and 7 are done; item 1 was done on main; item 5 is another lane. Item 3 draws a note under the guest line; item 6 drops the empty Settings heading (the categories feature itself is parity row U-003, missing).

1. **Rules lose the Delivered-to condition.** A rule Bulwark wrote on Delivered-to is shown as From
   and saved as `header :contains "X-Unknown"` (`src/sieve.rs:330-335`), so it stops matching.
2. **Server-managed rules block** (Bulwark 1.22.0 `lib/sieve/server-rules.ts`) is moved after the
   user's rules on save (`src/sieve.rs:10`). Keep it where it is.
3. **Guest list with no way to answer (F73).** The Accept, Maybe and Decline buttons are never
   drawn; the guest list says "waiting" with no way to answer and no explanation. Explain it now
   (or hide the "waiting" wording); answering invitations is wave 2. Done 2026-12-09: the buttons are drawn (group D restored).
4. **Admin**:
   - the Accounts Quota column is always empty (`src/admin.rs:215` reads `quota`; v1.2.4 has
     `quotas.maxDiskQuota`);
   - the ManageSieve metric id is wrong (`sieve.connection-start` should be
     `manage-sieve.connection-start`, `src/dashboard.rs:478, :535`; this closes ROADMAP S2);
   - Admin disappears without a word when no API key is stored for that server.

   The dashboard's "You do not have permission" without a valid licence (`src/dashboard.rs:731` only
   knows `unknownMethod`) does not affect the owner's Enterprise server. It moves to wave 3 as a
   fallback.
5. **Masked addresses**: done on `fix/masked-addresses` (2026-12-09): never hidden without a word (no capability, sign in again with a button that restarts the browser sign-in, refused by the server), composer "New masked address" gated the same way, domain picker (`emailDomain`), Security page says why instead of "Nothing to manage". The cause on the owner's server is still to confirm with the read-only checks above.
6. **Contact categories** Settings section is an empty heading (`src/contacts.rs:710,717` have no
   caller). Wire it or drop the heading.
7. **parity.csv** corrections from both audits.

## Wave 2: missing, high value for one person

| Gap | Size | Where it is documented |
| --- | --- | --- |
| Rich composer on by default (was behind `MDMAIL_RICH_COMPOSE=1`, `src/compose.rs:917`). **Done on `wave2/rich-default` (2026-12-09)**: the rich editor is the default unless "Plain text only" is on (Bulwark: isHTML = !plainTextMode), read live; `MDMAIL_RICH_COMPOSE=0`/`1` still forces a mode. An open composer keeps the mode it opened with; text signatures are edited in the rich body. **Replies and forwards done on `wave2/rich-replies` (2026-12-09)**: replies and forwards open with the toolbar; the quoted original is one atomic block in the rich body (drawn in quote ink, folded/opened by the pill with its attribution, kept verbatim), removed whole by Backspace at it, a selection, or the body menu's "Remove quoted text" (one undo step); text and signatures above or below it are editable; "Edit quoted text as plain text" moves the draft to the text area to edit the quote's lines; drafts reopen with the toolbar. Not yet: signatures with pictures or tables, and bodies with images, tables or code still open in the plain body without the toolbar (the rich surface has no layout for those blocks); a reopened draft without formatting opens in the plain body | L | ROADMAP #1 |
| Sender check shown: forged/unverified From warning and an SPF/DKIM/DMARC details panel (verdict already in `auth.rs`, `trust.rs`). **Done** on `wave2/sender-check` (2026-12-09): reader banner with Bulwark 1.22.2 wording (failed / unverified, sent-from host, caution line) and a Details toggle listing our server's SPF/DKIM/DMARC results; only when the results are our server's own. Not yet: a details panel for mail that passes (needs the expandable header, audit-mail row 51) | M | audit-mail |
| Answer invitations you receive: restore archived group D (owner: yes, 2026-12-09). Done 2026-12-09 (wave2/invitations): reader banner, Accept/Maybe/Decline in the calendar, guests in the editor (F73 fixed) | M | audit-other, ARCHIVE.md |
| Templates, with 1.22.2's "Save as template": restore archived group P (owner: yes, 2026-12-09). **Done on `wave2/templates` (2026-12-09)**: group P reverted and reconciled; "Save as template…" in the reader's More menu | M | audit-mail, ARCHIVE.md |
| Two-step sign-in setup QR code (`src/security.rs:500-503` shows only the secret). **Done on `wave2/account-smalls` (2026-12-09)**: a "QR code" row (Show) opens the otpauth link as a QR code beside the secret and link (`qrcode` crate) | S | audit-other |
| Saved searches (1.22.2) — done: `saved_searches.rs`, Filters panel "Save search"/"Update saved search", listed in the search dropdown, synced by device sync (mail section) | M | audit-mail |
| Stalwart 1.2 server-side mail rules (`x:MailRule`, where Outlook and WebUI rules live) shown read-only next to Filters; junk lists are ROADMAP S5. Done 2026-12-09 (wave2/server-rules): Filters > Server rules, says why when the server has none | S | audit-other, ROADMAP S5 |
| Whole-account mail backup (`mailexport::export_account`, no entry point). **Done on `wave2/account-smalls` (2026-12-09)**: Backup & sync > Mail files, "Save all mail as EML files" / "as MBOX files", with the progress card, Cancel and a result message | S | audit-other |
| Mail-apps setup panel (IMAP/SMTP/DAV hosts and ports next to App passwords). **Done on `wave2/account-smalls` (2026-12-09)**: "Use your mail in other apps" in Password & sign-in, read from the server's autoconfig document (`mail_apps.rs`), a Copy button per address | S | audit-other |

## Wave 3: small everyday gaps (S each)

Mark as read after replying (Bulwark's default); restore from Trash to the original folder and Move
to Inbox from Archive; Edit as new; archive after replying and file in folder after send; copy to a
folder in the same account; Empty folder and Run rules on a folder (**these first six done on
`wave3/mail-actions`, 2026-12-09**: Reading > "Mark as read after replying or forwarding" (on);
Archive slot is Restore in Trash (back to the folder this device saw the message leave, else
Inbox) and Move to Inbox in Archive; "Edit as new" on Sent mail (message menu and More);
Composing > "Archive after replying" and the composer's "File in folder" (after the Undo
window); "Copy to" lists the message's own account first (adds the folder); "Empty folder…" and
a "Rules" submenu on a folder's menu); Favourites and hiding unsubscribed folders; search filters and syntax (to, subject, before, `body:`, size, untagged);
composer shortcuts (Ctrl+S, Ctrl+Shift+Enter, Ctrl+K, `n`); create event from a message; event
editor fields from 1.21.3 to 1.22.1 (status, meeting link, overlap warning, default length);
export event as .ics and Files copy/paste/duplicate (code exists, no UI); reply-only addresses;
Admin domain DNS records and queue failure details (done 2026-12-09, wave2/server-rules: Enter or double-click a row); the Admin dashboard's message when the server
has no valid licence (fallback); OS high contrast and reduced motion on Linux and macOS.

Done on `wave3/folders-search` (2026-12-09):
- **Favourites and hiding unsubscribed folders**: a Favourites section at the top of the sidebar
  (Add to / Remove from Favourites replaces Pin folder; Move up / Move down on a favourite's row;
  at most 50), the folder stays in its tree place. Settings > Folders & tags > Hide unsubscribed
  folders (`hideUnsubscribedFolders`, synced), and "Hide from sidebar" in a folder's menu while it
  is on. Favourites keep mdmail's `pinnedFolders` key (old pins become favourites).
- **Search filters and syntax**: `body:`, `larger:` / `smaller:` (KB; `k`/`m` suffixes),
  `is:untagged` / `has:notag`; the Filters panel has From, To, Subject, Body, Has the words, Date,
  Read, Before, Larger/Smaller than (KB), Has attachment, Starred and No tags. Bulwark's own query
  syntax has no `body:` or size operators (only its panel does); mdmail's panel writes into the
  query, so it needs them.
- **Composer shortcuts**: Ctrl+S saves the draft, Ctrl+Shift+Enter opens Schedule send (Bulwark's
  meaning, not Send), Ctrl+K inserts a link in the rich body (it was already bound there; outside
  the body it stays the palette), `n` opens the next unread message (Bulwark's meaning; in an
  open conversation `n` stays Next message).
- **Reply-only addresses**: Account > Your addresses > "Offer for new mail" on each address but
  the default (`replyOnlyIdentities`, per account, synced); a new message's From leaves them out,
  replies, forwards and drafts still use them; making one the default clears its mark.

Done on `wave3/calendar-files` (2026-12-09): create event from a message (reader menu "Create
event…": subject without prefixes, the text cut at 4000 characters, sender and recipients as
guests; Bulwark's link back to the mail is a `mid:` Message-ID line on the desktop); event editor
Status (organizer only), Meeting link (its own field; Location is a place only), the overlap
warning and Settings > Calendar > Default event length; Export as .ics in the event menu; Files
Cut, Copy, Paste (menus, empty-space menu, Ctrl+X/C/V) and Duplicate on a file; the Admin
dashboard's message when Stalwart refuses metrics for want of a valid Enterprise licence.

## Settings reorganisation

Bulwark's order and names, adapted for a desktop app. The nav has no headings except **Mail** and
**Apps**. Pages the server can't support are hidden from the nav; search still finds them and says
why.

| Group | Pages |
| --- | --- |
| top | Account · Password & sign-in · Privacy & security · Notifications · General · Desktop app · Appearance · Accessibility |
| Mail | Message list · Reading · Composing · Folders & tags · Filters · Out of office · Recover deleted items |
| Apps | Calendar · Contacts · Files · AI Assistant (where Bulwark lists Add-ons) |
| bottom | Backup & sync · Troubleshooting · About & updates |

Main moves: Addresses & signatures splits between Account (addresses) and Composing (signature and
reply switches); Deleting & retention joins Message list; Rules & auto-reply becomes Filters and Out
of office; startup and link handling leave General for Desktop app; remote content, read receipts
and sender pictures leave Reading for Privacy & security; masked addresses and the Stalwart admin key
live in Password & sign-in.

**Admin stays its own area** (Bulwark keeps admin under `/admin` too; mdmail's Admin is wide
read-only tables, not preferences). It gets Bulwark's admin layout: a sidebar grouped Dashboard /
Server / Operations / System, Monitoring split from the dashboard, and a search box.

What carries over: the saving rules are keyed by setting and move unchanged; scope chips stay;
every page gets "earlier names" for search; saved setting keys don't change, and the open page is
not saved across restarts, so nothing needs migrating. Risk: the ids `privacy` and `backup` change
meaning; the places that name them and about 16 tests change in lane 2.

**Owner's decision (2026-12-09):** Accessibility follows Bulwark: the 10 settings it puts there
(text size, message text size, show messages as, plain-text font, actions button, unread counts,
notification duration, the three confirm-before switches) move to Accessibility. No new
Accessibility features for now.

Lanes, in order (S about half a day, M one to two days; detail in settings-plan.md §7):

1. Page ids and labels, no moves (S). Done 2026-12-09, with F67 (page id constants).
2. Swap `privacy`→`security` and `backup`→`about`, split out Troubleshooting (M). Done 2026-12-09 (branch `settings/lane2-ids`).
3. Privacy & security page (S). Done 2026-12-09 (branch `settings/lane3-privacy`).
4. Account absorbs Addresses (M). Done 2026-12-09 (branch `settings/lane4-account`).
5. Filters, Out of office and Recover deleted items as their own pages (M). Done 2026-12-09 (branch `settings/lane5-rules`).
6. Desktop app page (S). Done 2026-12-09 (branch `settings/lane6-desktop`).
7. Message list absorbs Deleting & retention (S). Done 2026-12-09 (branch `settings/lane7-messagelist`).
8. Reading › Downloads (S). Done 2026-12-09 (branch `settings/lane8-reading`).
9. Notifications regroup (S). Done 2026-12-09 (branch `settings/lane9-notifications`).
10. Accessibility homes, as Bulwark (M). Done 2026-12-09 (branch `settings/lane10-a11y`).
11. Capability gating (M). Done 2026-12-09 (branch `settings/lane11-capabilities`). Recover deleted items also needs a password or app-password session: no
    OAuth scope except `full` (which mdmail never asks for) allows `x:ArchivedItem` on v1.2.4.
    Pages that signing in again would fix stay visible with a "Sign in again" button (owner, 2026-12-09).
12. Bulwark's search matcher (M). Done 2026-12-09 (branch `settings/lane12-search`): word-prefix, all words in one row,
    a one-word query under six letters skips descriptions; Bulwark's English synonyms on the matching rows.
13. Admin layout (M, can run any time after lane 1). Done 2026-12-09 (branch `settings/lane13-admin`): Bulwark's
    groups (Dashboard; Server; Operations; System with Monitoring and Logs), a search box, a description line and chips.
14. Clean-up and CHANGELOG (S). Done 2026-12-09 (branch `settings/lane14-cleanup`): the eleven Accessibility pointer rows are out of the schema (never drawn, so users see no change; search aliases for their words are left to another lane), a test checks no page keeps an empty heading, the CHANGELOG has the Settings entry.
15. ~~Section chips under the page title~~ — **scrapped by the owner (2026-12-09): no SectionNav jump chips in Settings. Do not propose again.**

## Suggested order of work

Wave 1 first (one or two lanes, all small, fixes things that are wrong). Then Settings lanes 1–9,
which also give the wave 2 and 3 features their homes, with wave 2 features alongside. Then lanes
11–14 and wave 3.
