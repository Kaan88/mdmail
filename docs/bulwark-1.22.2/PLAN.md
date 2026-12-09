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
from 2026-11-10 and got this wrong.)

mdmail detects them exactly as Bulwark does: the section shows only when the session lists
`urn:stalwart:jmap` (or the Inbuxa capability) in the account's `accountCapabilities`
(`src/masked.rs:52`, `src/server_settings.rs:531`); without it the section is hidden with no word.
Most likely cause: a browser (OAuth) sign-in whose token lacks Stalwart's scopes, so the session
leaves `urn:stalwart:jmap` out. To confirm (read-only): read the session's `accountCapabilities` for
the account, and compare a fresh browser sign-in (0.9.0 asks for the scopes) with an app-password
sign-in.

Fix (S), whatever the cause: never hide silently. Say why the section is missing (no capability,
sign in again to allow it, refused by the server), gate the composer's "New masked address…" and the
search hits the same way, and add Bulwark 1.22.0's domain picker (#1703).

## Wave 1: things that are wrong today (S each)

1. **Rules lose the Delivered-to condition.** A rule Bulwark wrote on Delivered-to is shown as From
   and saved as `header :contains "X-Unknown"` (`src/sieve.rs:330-335`), so it stops matching.
2. **Server-managed rules block** (Bulwark 1.22.0 `lib/sieve/server-rules.ts`) is moved after the
   user's rules on save (`src/sieve.rs:10`). Keep it where it is.
3. **Invitation buttons do nothing.** Accept, Maybe and Decline are drawn
   (`src/ui/calendar_page.rs:3040`) and are a no-op (`src/ui/window/calendar_view.rs:793`). Hide
   them now; answering invitations is wave 2.
4. **Admin on Stalwart Community**: the dashboard says "You do not have permission"
   (`src/dashboard.rs:731` only knows `unknownMethod`), and the Accounts Quota column is always empty
   (`src/admin.rs:215`). Admin also disappears without a word when no API key is stored for that
   server.
5. **Masked addresses**: find the cause on the owner's server, then the fix above.
6. **Contact categories** Settings section is an empty heading (`src/contacts.rs:710,717` have no
   caller). Wire it or drop the heading.
7. **parity.csv** corrections from both audits.

## Wave 2: missing, high value for one person

| Gap | Size | Where it is documented |
| --- | --- | --- |
| Rich composer on by default (now behind `MDMAIL_RICH_COMPOSE=1`, `src/compose.rs:917`) | L | ROADMAP #1 |
| Sender check shown: forged/unverified From warning and an SPF/DKIM/DMARC details panel (verdict already in `auth.rs`, `trust.rs`) | M | audit-mail |
| Answer invitations you receive: restore archived group D (owner: yes, 2026-12-09) | M | audit-other, ARCHIVE.md |
| Templates, with 1.22.2's "Save as template": restore archived group P (owner: yes, 2026-12-09) | M | audit-mail, ARCHIVE.md |
| Two-step sign-in setup QR code (`src/security.rs:500-503` shows only the secret) | S | audit-other |
| Saved searches (1.22.2) | M | audit-mail |
| Whole-account mail backup (`mailexport::export_account`, no entry point) | S | audit-other |
| Mail-apps setup panel (IMAP/SMTP/DAV hosts and ports next to App passwords) | S | audit-other |

## Wave 3: small everyday gaps (S each)

Mark as read after replying (Bulwark's default); restore from Trash to the original folder and Move
to Inbox from Archive; Edit as new; archive after replying and file in folder after send; copy to a
folder in the same account; Empty folder and Run rules on a folder; Favourites and hiding
unsubscribed folders; search filters and syntax (to, subject, before, `body:`, size, untagged);
composer shortcuts (Ctrl+S, Ctrl+Shift+Enter, Ctrl+K, `n`); create event from a message; event
editor fields from 1.21.3 to 1.22.1 (status, meeting link, overlap warning, default length);
export event as .ics and Files copy/paste/duplicate (code exists, no UI); reply-only addresses;
Admin domain DNS records and queue failure details; OS high contrast and reduced motion on Linux
and macOS.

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

1. Page ids and labels, no moves (S).
2. Swap `privacy`→`security` and `backup`→`about`, split out Troubleshooting (M).
3. Privacy & security page (S).
4. Account absorbs Addresses (M).
5. Filters, Out of office and Recover deleted items as their own pages (M), with 6. Desktop app page (S).
7. Message list absorbs Deleting & retention (S).
8. Reading › Downloads (S).
9. Notifications in Bulwark's order (S).
10. Accessibility homes, as Bulwark (M).
11. Capability gating (M).
12. Bulwark's search matcher (M).
13. Admin layout (M, can run any time after lane 1).
14. Clean-up and CHANGELOG (S).
15. Optional: section chips under the page title (S–M).

## Suggested order of work

Wave 1 first (one or two lanes, all small, fixes things that are wrong). Then Settings lanes 1–9,
which also give the wave 2 and 3 features their homes, with wave 2 features alongside. Then lanes
11–14 and wave 3.
