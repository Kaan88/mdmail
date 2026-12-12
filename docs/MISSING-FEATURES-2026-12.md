# Missing features for later consideration (2026-12-12)

From the settings audit ([reviews/settings-audit-2026-12-12.md](reviews/settings-audit-2026-12-12.md),
Tables 3 and 4): Bulwark 1.22.2 settings and Stalwart v1.2.4 account features mdmail lacks. The owner has
not picked any yet. Numbers are stable, so a pick can say "10, 12, 46".

Left out because they're already decided: accessibility (paused), printing (cut), plugins (removed),
team and shared-mailbox features (archived, [ARCHIVE.md](ARCHIVE.md)), MCP (not wanted), web-only items,
and "Show advanced settings" plus the unified mailbox options (already in the redesign queue).

## Bulwark settings mdmail lacks

**Account**
1. Your name as its own row (today inside "Edit address").
2. Open this account at start.
3. Reorder accounts.
4. Switch account by clicking it on the Account page.
5. Account list backup: save the signed-in account list to a file to set up another computer in one
   step, optionally with passwords.
6. Unified Unread and Starred: virtual folders with all unread or starred mail across accounts.

**Privacy & security**

7. App lock: PIN or Windows Hello, now or after a period of inactivity.
8. Usage info and crash reports sent to the developer (mdmail sends nothing).
9. Client certificates for servers that require them (the owner's server doesn't).

**Notifications**

10. Quiet hours: Do Not Disturb on a schedule.
11. Test the notification sound.
12. Flash the taskbar on new mail.
13. Registered devices: phones and browsers receiving push for the account, with Revoke (Stalwart
    `PushSubscription`).

**General**

14. Language (mdmail is English-only; large).
15. Time zone other than the computer's.
16. Introductory tour.

**Desktop app**

17. Reopen after a restart.
18. Message windows: open on double-click, compose in a window, reopen windows at start.
19. Global shortcut to show mdmail, and Quick compose from any app.

**Appearance**

20. Themes gallery.
21. Density "Regular without avatars".
22. Reading pane at the bottom.
23. Account avatars on the left bar.
24. "Search bar on top" layout (Gmail-style).
25. Compose button placement.

**Message list**

26. Columns view (Outlook-style From / Subject / Date / Size).
27. Custom sort order, up to 3 levels, per folder or all.
28. Reorganize existing archive into a changed year/month layout.

**Reading and Composing**

29. Double-click opens the message in a window (with 18).
30. Download filename templates for `.eml` and attachments.
31. Right-to-left editing.
32. Quoted text in replies collapsed or expanded.
33. Your own attachment-reminder words.
34. Templates: import, export, duplicate.
35. Signatures: "Same as <other address>" and a formatted signature editor.

**Folders & tags**

36. Folders in Settings: move several, drag to reorder, add a subfolder.
37. Tags: sidebar visibility (show / if unread / hide), order, custom colours, "Scan for tags".

**Filters**

38. Reset an unparseable script to the visual builder.
39. Validate Sieve without saving.
40. Show each filter's conditions and actions in the list.

**Out of office**

41. Block my calendar while away.
42. Formatted reply editor with preview (today raw HTML).

**Recover deleted items**

43. Select several and restore at once.

**Calendar**

44. Organize invitations as (Stalwart `ParticipantIdentity`).
45. Tasks as their own view.
46. Per-calendar: default reminders, order, custom colour, "Clear all events", events/tasks/both.
47. Import and subscribe in Settings, plus the CalDAV address to copy.

**Contacts, Files, Backup, About**

48. Rename and delete contact categories.
49. Files as a drive and two-way synced folders, like OneDrive (large).
50. Import mail in Settings: mbox, PST, Thunderbird/Outlook discovery.
51. Detailed logging per area.
52. Source code link and commit in About.
53. Update channel (Beta) and "Install older version" (overlaps with Hub).
54. Offline storage limits and "clear local data".

## Stalwart account features mdmail doesn't show

55. Passkeys: list, add, rename, delete (`x:Passkey`).
56. Signed-in apps: every OAuth grant with scopes, last use and IP, with Revoke (`x:OAuthGrant`).
57. App passwords and API keys: limited permissions, and editing name, expiry and allowed IPs.
58. Server blocked and safe sender lists (`x:BlockedSender`, `x:SafeSender`).
59. Edit the server's own mail rules (`x:MailRule`; mdmail lists them read-only).
60. Working hours on the server for free/busy (`x:CalendarSettings.workingHours`).
61. Spam training samples: view and delete (`x:SpamTrainingSample`).
62. Several Sieve scripts: list, switch, rename, delete.
63. Account settings on the server: display name, language, time zone, encryption header protection
    (`x:AccountSettings`).
64. Encryption keys in detail: fingerprint, warnings, key options (`x:PublicKey`).
65. Masked addresses: prefix, expiry, website, created date (`x:MaskedEmail`).
66. Archive (Enterprise only): extend retention, purge, download (`x:ArchivedItem`).
67. Per-calendar: include in free/busy, time zone, description.
68. Address book description and order.

Assistant's suggested shortlist (not decided): 10, 12, 17, 19, 46, 56, 57, 58.
