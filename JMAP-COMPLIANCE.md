# How mdmail uses JMAP

The rules mdmail's client follows (`src/jmap.rs` and its callers), and where it differs from the standards on purpose. From a review
in November 2026, updated on 2026-12-29. Standards: RFC 8620 (core), 8621 (mail), 9425 (quotas), 9610 (contacts), 9661 (Sieve), the
JMAP Calendars draft, and Stalwart's own extensions.

## Requests

- **Session:** found through `/.well-known/jmap`. Redirects are followed by hand, only within the same origin. When `sessionState`
  changes, the session is read again.
- **Capabilities** are read at account level first. Stalwart publishes an empty submission object at session level, which once kept
  delayed sending switched off.
- **Server limits are respected:** calls are split over several requests unless they refer to each other, `get` and `set` are cut into
  chunks, request and upload sizes are checked first, and a gate keeps the number of requests at once within the limit.
- **Queries are paged** (`query_all`), because a server may return fewer results than asked for.
- **Retries:** a request that only reads is repeated once after `Retry-After`. **A write is never repeated blindly**, because it may
  already have been done.
- **Stalwart 1.3 and 1.4** differ in event participants and in accepted file names. `src/jmap_compat.rs` translates both ways for every
  request except the assistant's raw JMAP tool.

## Staying up to date

- **Push** uses the event stream with a 30 s ping. A stream that stays silent is dropped and opened again with growing pauses. Every
  time it opens, everything shown is synced once, so nothing is missed in between.
- **Changes, not reloads:** folders and lists use `/changes` and `/queryChanges`, and fall back to a full reload when the server cannot
  calculate them, when there are too many, or when the state went backwards, as after a restored backup.
- **Load more** continues from the last loaded message, so new mail cannot shift the page.

## Writing

- **`ifInState`** guards every change that depends on what was read: templates, filter scripts, calendars, events, contacts, files and
  the assistant's changes. Flags, moves and tags change one property, so repeating them does no harm.
- **Patch paths** are escaped as JSON pointers. Tags are checked for allowed characters.
- **Sending:** the draft, the submission and the move to Sent go in one request. Delayed sending and Undo use the server's hold time
  (`HOLDFOR`), at most 7 days, Stalwart's default. Undo brings the message back to Drafts.

## Different on purpose

| Topic | mdmail |
|---|---|
| `queryChanges` | sent without `maxChanges`, because Stalwart would stop halfway without saying so; `Email/changes` sets the limit |
| Repeating events | expanded by mdmail, so a series is read once |
| Long messages | read again with a higher limit when the server cut them |
| Contact categories | written whole, because Stalwart refuses a change to one category on a card without any |
| Files | filtered by mdmail, because Stalwart cannot filter by folder |

## Not used

- **`MDN/send` and `MDN/parse`:** Stalwart has them since 1.2; mdmail still writes read receipts itself (`src/mdn.rs`).
- **Push subscriptions and WebSocket:** a desktop app has no public address, and the event stream is enough.
- **`expandRecurrences`:** see above.

`MDMAIL_JMAP_TRACE=<file>` logs the method names of each request, never their content.
