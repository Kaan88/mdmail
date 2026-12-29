# What mdmail leaves out

Decided by the owner on 2026-11-25, with later changes named. The rows in [spec/parity.csv](../spec/parity.csv) say `wont-do` or
`deferred` and point here. Team and organisation features are in [ARCHIVE.md](ARCHIVE.md). Do not propose a cut feature again unless
the owner asks.

## Cut

| Feature | Why | Rows |
|---|---|---|
| Plugins | not used, and the largest cost to keep; the assistant and spam score are built in | G-081 |
| Writing in the admin area, apart from the Actions tab | Stalwart's web admin does it | G-080 |
| File sync, WebDAV, editing Office files on a server | cost | G-083 |
| Public links to files (2026-12-02) | need the owner's own server version | G-079 |
| Offline mode and outbox | mdmail needs a connection | G-082 |
| Other languages, own time zone and date format | English; the rest follows the system | G-060, G-071, G-072, S-timeZone, S-dateLocale, S-keyless-021 |
| Delegation, impersonation, organisation notices | not used | G-084, G-086, S-proInterface |
| App lock | the system's lock screen covers it | G-031, S-keyless-015 |
| Sharing folders, calendars and address books | not used | G-043 |
| Printing | never used | G-008, G-010, G-074 |
| Light message renderer (Blitz) | heavy to build, not used | part of G-013 |
| Tour | not needed | G-085, S-keyless-020 |
| Phone and web-only items: swipes, push relay, phone layout | desktop only | S-swipeLeftAction, S-swipeRightAction, S-pushRelayUrl |
| Messages as columns, own sort order, reading pane at the bottom | two-line rows, newest first, pane right or off | G-062, S-listColumns, S-messageListOrderScope, S-keyless-039 |
| Category tabs, cards for bookings and shipments | not used | part of G-073 |
| Right-to-left editing | | S-rtlEditingSupport |
| Find a time | not used, uncertain server support | G-009 |
| Own words for the attachment reminder, sidebar apps | | G-067 |
| Your own file name templates for downloads | the rules for spaces, case and accents stay | part of G-068 |
| Messages in windows of their own | one window; only the composer has its own, on Windows | part of G-055 |
| Hide company calendars, detailed logging switch, keep apps loaded | | S-debugMode, S-keepAppsLoaded |
| "Organize invitations as" | the organiser is the sign-in address | S-keyless-050 |
| Contacts directory (2026-12-07) | never finished | N-002, [ARCHIVE.md](ARCHIVE.md) R |
| Jump chips in Settings | scrapped by the owner | |

## Later, if the owner asks

- Themes gallery and imported themes [G-070].
- Contact activity and related people [G-011].
- More screen reader support, together with the paused accessibility work.
- Visual signature editor [G-024], planned in [ROADMAP.md](../ROADMAP.md).
- Dragging files and messages out to the file manager.

## First cut or postponed, then built

A window for the composer (Windows only); Linux; the script editor for filters; pasting pictures; hover actions; date picker; meeting invitations and templates (both restored 2026-12-09).
