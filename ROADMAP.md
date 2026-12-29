# Roadmap

mdmail is a mail, calendar, contacts and files client for one person using their own Stalwart accounts. It
started as a functional clone of Bulwark webmail with a look of its own; Stalwart is now the only
compatibility target.

This file holds what may still be built and what the owner has decided. Faults are in [GAPS.md](GAPS.md).
How mdmail got here is in [CHANGELOG.md](CHANGELOG.md) and [docs/HISTORY.md](docs/HISTORY.md).

**Done means** it works end to end in the real app, and any server write was checked on a test account.

Sizes: S = up to 2 days, M = up to a week, L = several weeks.

## Planned

1. **Remove what is derived from Bulwark** (filters format, templates, ported code), in mdmail, the Android app and
   the Thunderbird build. It starts when the owner says so. Leaving the AGPL is decided after that.
2. **Visual signature editor** (S) [G-024]. Signatures are edited as cleaned HTML source today.
3. **Font pass** (S) [G-092]. Compare text sizes and weights across the views.
4. **Drag a message out as `.eml`** (M). May need `winit` 0.31 ([docs/CRATES-PLAN.md](docs/CRATES-PLAN.md)).
5. **Calendar:** show and edit event categories, a mark on private events, "this event is in the past, guests are
   not notified", and a new task from a right-click on a day (S each).

## Stalwart features mdmail does not use yet

- **Edition and permissions from `GET /api/account`**, in place of guessing from error texts (S).
- **Connected apps:** list and revoke OAuth grants, `x:OAuthGrant` (S–M).
- **Blocked and safe senders on the server:** `x:BlockedSender`, `x:SafeSender` (S–M).
- **Read receipts through `MDN/send`** and `MDN/parse`, in place of the receipt `src/mdn.rs` builds (S–M).
- **Resume large downloads** with HTTP `Range` and `ETag` (S).
- **Restore from Recover deleted items:** check on a live server that events, contacts, files and filter scripts come
  back, not only mail (S).
- **Working hours** from `x:CalendarSettings` (M).
- **Server mail rules** (`x:MailRule`) are shown read-only. Editing them, or using them in place of our own Sieve, is a
  design choice (L).
- **Booking pages, polls and video meetings** (Stalwart 1.3) only if someone asks for them.

All other candidates have fixed numbers in [docs/MISSING-FEATURES-2026-12.md](docs/MISSING-FEATURES-2026-12.md), so a
pick can say "10, 12, 46".

## Waiting for the owner

- **Assistant and tasks:** clearing a task's due date keeps its fixed-time and email reminders, unlike the task
  editor. Is that right?
- **Settings, account scope:** Composing's templates, Privacy's trusted list and the assistant's memory act on an
  account that the page does not name. An account chooser would change which account those pages edit.
- **Settings, Out of office:** the instant reply switch and the dates sit beside a drafted message. One edit-then-save
  flow would change when the reply goes live.
- **New profiles start with Show advanced settings on.** Turning it off would also hide those settings for everyone
  who never touched the switch.
- **Sign-in without the account-security permissions** could be offered as a choice.

## Decided, do not reopen without the owner

**Scope**
- Accessibility work beyond what is built is paused. Printing and plugins are cut. The full list of cuts is in
  [docs/FEATURE-CUT.md](docs/FEATURE-CUT.md).
- Team and organisation features are archived, each with its revert commit, in [docs/ARCHIVE.md](docs/ARCHIVE.md).
- Admin pages stay read-only apart from the Actions tab.

**Settings**
- Every setting has one home. No link rows to other pages.
- No jump chips under page titles.
- A page that signing in again would fix stays visible, with the reason and a "Sign in again" button.
- mdmail works with whatever sign-in method is used. When a browser sign-in lacks a permission, say "sign in again"
  instead of failing or hiding the section.
- Storage notes only on rows that are stored somewhere other than the rest of their page.
- Pages are left-aligned. Settings names stay as they are, so saved settings keep working.

**Mail, calendar and assistant**
- Messages marked `$phishing` keep their warning and blocked links.
- The task panel saves each change at once; it has no Cancel or Save.
- Text completion and known names for the spell check are learned on the device, without AI, and only counts are kept.
- The assistant always asks before sending and deleting, also in Automatic mode.

**Releases**
- They wait for the owner's approval: [docs/RELEASING.md](docs/RELEASING.md).
- Updates are not signed with a key of our own, and do not need to be. Size and SHA-256 are checked.
