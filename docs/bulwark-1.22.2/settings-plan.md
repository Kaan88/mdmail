# mdmail Settings reorganisation after Bulwark 1.22.2: design study

Read-only study. Sources: Bulwark webmail at `bulwark-webmail` (HEAD `489a6eb`), mdmail `main` at `c1cea351`.
Nothing was built or changed. Labels are quoted from `locales/en/common.json` (Bulwark) and from the Rust row builders (mdmail).

Scope: one person on their own Stalwart accounts. The team and organisation features in `docs/ARCHIVE.md` are out of scope. Admin is in scope (see §4).

---

## 1. Bulwark's settings IA

### 1.1 Shell, nav and order

- Route `/[locale]/settings/[[...segments]]`, which is `/settings/<tab>[/<section>]`. Component: `components/settings/settings-app.tsx`.
- Left nav in four groups (`components/settings/settings-tab-icons.ts` `SETTINGS_NAV_GROUPS`). Only **Mail** and **Apps** have headings. A rule separates each group.
- Under the nav sit the **Show advanced settings** switch and Sign out. On the phone the nav is a screen of its own with Back.
- Each page starts with a **SectionNav** jump row: one chip per section, shown when the page has 2 or more sections. (Bulwark only; mdmail scrapped this, owner 2026-12-09.)

| # | Group | id | Label (en) | Shown when (capability gate) |
|---|---|---|---|---|
| 1 | top | `account` | Account | always |
| 2 | top | `security` | Password & sign-in | `stalwartFeaturesEnabled` (Stalwart management API). Inside the page, the Stalwart management capability (`urn:stalwart:jmap`, `lib/stalwart/management-capability.ts`) decides; without it the page shows a "not available" note |
| 3 | top | `privacy` | Privacy & security | always |
| 4 | top | `sharing` | Sharing | principals + share targets (**archived team feature**) |
| 5 | top | `notifications` | Notifications | always |
| 6 | top | `general` | General | always |
| 7 | top | `desktop` | Desktop app | desktop bridge present |
| 8 | top | `offline` | Offline | not the Lite build (**cut in mdmail**) |
| 9 | top | `appearance` | Appearance | always |
| 10 | top | `accessibility` | Accessibility | always |
| 11 | mail | `message_list` | Message list | always |
| 12 | mail | `reading` | Reading | always |
| 13 | mail | `composing` | Composing | always |
| 14 | mail | `organize` | Folders & tags ("Folders" when custom keywords are off) | always |
| 15 | mail | `filters` | Filters | `supportsSieve()` |
| 16 | mail | `vacation` | Out of office | `supportsVacationResponse()` |
| 17 | mail | `recovery` | Recover deleted items | server answers the recovery probe (`x:ArchivedItem` is Enterprise-only, still so in Stalwart v1.2.4, `stalwart/crates/jmap/src/registry/mod.rs:27@v1.2.4`; the owner's server is Enterprise) |
| 18 | apps | `calendar` | Calendar | `supportsCalendars()` and feature on |
| 19 | apps | `contacts` | Contacts | feature on |
| 20 | apps | `files` | Files | `supportsFiles()` |
| 21 | apps | `files_sync` | Files on this computer | desktop sync engine (**cut**) |
| 22 | apps | `addons` | Add-ons, with plugin pages indented below | plugins / sidebar apps (**cut**) |
| 23 | bottom | `backup` | Backup & import | always |
| 24 | bottom | `troubleshooting` | Troubleshooting | listed **only with Advanced on**. Search and links open it anyway |
| 25 | bottom | `about` | About (desktop: **About & updates**) | always |

Admin and team scoping: `managedAccountId` cuts the list to filters, vacation, calendar and contacts for a shared account. That is a team feature and out of scope. Bulwark has no admin page inside user Settings: admin is a separate area (§1.6).

### 1.2 Groups and controls per page (en labels, in page order)

`ADV` marks a row shown only with Advanced on. `when=` marks a conditional row. Source: `lib/settings-search.ts` `tabSearchEntries`. A test renders every page and checks that each entry has a row, so the list matches what is drawn.

- **Account**:
  - Profile: Your name, Email address, Authentication, JMAP server ADV, Storage usage
  - Email addresses: Your addresses (identities), Sub-addressing, Sub-address delimiter ADV
  - Logged-in accounts (multi-account)
  - Sign out
  - Account archive
- **Password & sign-in**:
  - Account security: Two-step sign-in, Change password, App passwords, API keys ADV
  - Other apps and devices (sessions), Use your mail in other apps (IMAP/SMTP/DAV setup), Link the mobile app
  - Encryption ADV: Encryption at rest
  - Masked addresses (this section is in `account-security-settings.tsx`)
- **Privacy & security**:
  - App lock
  - Images & external content: External content, Trusted senders, Sync with address book
  - Read receipts: Request read receipts by default, Request delivery notifications by default, Respond to read-receipt requests
  - Sender pictures: Pictures from company websites, Refresh sender icons, Show avatars in the Junk folder ADV
  - Usage info and crash reports (desktop)
  - Notifications relay (browser)
- **Notifications**:
  - Do not disturb: Pause notifications
  - New mail: Email notifications, Sound for new mail, Unread count on the tab and app icon, Count unread mail in all accounts
  - Calendar notifications: Event notifications
  - Sound: Tone
  - On this computer (desktop): Flash the taskbar / Bounce the Dock, Quiet hours, With the window closed
  - Push (browser) and Registered devices ADV
- **General**:
  - Language, region & time: Language, Date format, Date format region ADV, Time format, Time zone, First day of week
  - Default apps (browser only)
  - Getting started (tour)
- **Desktop app**:
  - Starting and closing: Keep running in the tray when closed, Start when you sign in to your computer, Open again after a restart
  - App windows: double-click opens a window, always compose in a new window, reopen windows at start, always show the menu bar
  - Shortcuts from other apps: Show the app with a keyboard shortcut, Quick compose
  - Mail links and files: Default mail app
- **Appearance**:
  - Light or dark
  - Themes
  - Text & motion: Density
  - Layout: Interface layout, Mail layout, Toolbar position, Show toolbar labels
  - Sidebar: Compose button, Colorful sidebar icons, Show total message count, Account switcher, rail avatars
  - Printing: Print style
  - Experimental ADV: Pro interface
- **Accessibility**:
  - Presets
  - Accessibility button
  - Text and reading: Text size, Font, Plain text mail font, spacing ×4, Reading width, Reading mask
  - Colour and contrast: Contrast, Reduce transparency, Underline links, colour names, colour-blind palette
  - Motion: Reduce motion, Pause animated images
  - Keyboard and focus: Single-key shortcuts, Keyboard shortcuts, Focus outline, Always show focus
  - Pointer and touch: Large targets, Large pointer, Open on hover, Actions button on each message, Wider scrollbars
  - Mail: Show messages as, Message text size, Smallest text, Use my font and colours, Fit wide messages, Read aloud speed, compose font and size
  - Timing and mistakes: Notification duration, Confirm before sending, Confirm before deleting, Confirm before archiving, Warnings before sending
  - Alerts and distractions: Visual alerts, Unread counts
  - Screen readers: Announce new mail, Read the preview, Simple mode
  - Reset
- **Message list**:
  - Display: Group messages by conversation, Group by date, Show preview text, Message list order, Tint list rows by tag color, Show verification codes, Show attachments in the list, Show tags in the list
  - Quick actions: Quick hover actions
  - Deleting & archiving: Delete action, Archive in, Confirm before deleting several messages, Permanently delete Junk ADV
  - Loading & search ADV: Emails per page, Search in, Clear search when switching folders
  - Swipe (touch); Inbox type and Unread messages shown (Mountain View)
- **Reading**:
  - Opening: Mark as read, Mark as read after replying or forwarding, Double-click, Return to list after an action
  - Message display: Message spacing, Font for plain text mail (a link row), Always show emails in light mode, Always collapse quoted text
  - Attachments: click action, image previews, hide inline images
  - Downloads ADV: .eml / attachment / zip filename templates, Spaces, Lowercase, Strip diacritics, Collapse separators, After export
- **Composing**:
  - Editor: Plain text only, @mentions ×3, RTL ADV
  - Proofreading: check while typing, Writing language
  - Replying: Replies under the message, Quick reply, Quoted text in replies, Reply from the address it was sent to, Signature position / on new mail / on replies & forwards / delimiter ADV
  - Before sending: Undo send, Attachment reminder, Empty subject warning, Placeholder warning, Archive after replying
  - Email templates (restored 2026-12-09: the list, editor and delete live in Settings > Composing > Email templates, `server_settings.rs` rows `server.tpl*`; the reorganising lane should keep that section under Composing. "Save as template…" on a message is in the reader's More menu, not in Settings.)
  - Signatures
- **Out of office**:
  - Reply automatically, From (optional), Until (optional)
  - Your reply: Subject, Message
  - Forwarding: Forward messages
- **Filters**: Email filters, New rule, Raw Sieve editor ADV.
- **Folders & tags**:
  - Your folders, Hide unsubscribed folders
  - Standard folder roles ADV (Inbox, Drafts, Sent, Trash, Junk, Archive)
  - Email tags, Nested tags
  - Shared tags (team)
- **Recover deleted items**: one list.
- **Calendar**:
  - Calendar settings: opens in, default event length, invitations from mail, time in month view, light colours, timed events in month, week numbers, limit hours and visible hours, hide non-working days, free scrolling, hover preview, birthday calendar, tasks, free/busy
  - Calendar management: hide unsubscribed shared calendars, Import calendar, Subscribe to a calendar
- **Contacts**:
  - Contact list: group by letter, sort by last name, show directory, import, export
  - Address books
  - Categories
- **Files**:
  - Display: Show files as, Default sort, Sort direction
  - Icons: Show icons, Coloured icons, Thumbnails
  - Behavior ADV: Show hidden files
- **Backup & import**:
  - Settings backup: Export, Import (the settings-sync toggle sits here too)
  - Mail files: Import mail, Export all mail
- **Troubleshooting** (all ADV): Fix problems (Refresh cached data, Reset settings), Debug mode, Developer tools.
- **About & updates**: About, Updates (Check for updates, Update channel).

### 1.3 Account-backed and local settings

- **Server (JMAP/Stalwart) state, edited live**: identities, VacationResponse, Sieve, mailboxes and roles, calendars, address books, masked email, and the Stalwart management API (`lib/stalwart/*`: password, TOTP, app passwords, API keys, encryption at rest, sessions). Pages that are entirely server state: Password & sign-in, Out of office, Filters, Recover deleted items, the folder and tag lists, Calendar management, Address books, and Account > addresses.
- **Preferences**: one zustand store, `stores/settings-store.ts`, persisted as `settings-storage` in localStorage. Bulwark syncs it twice:
  - to its own web server (`/api/settings`, an encrypted blob)
  - to the account's private Inbox metadata (`stores/settings-metadata-sync.ts`, Stalwart 1.0 and later), with a timestamp per setting so the newer value wins
  - The user can turn sync off (`settingsSyncDisabled`).
- Bulwark marks scope in two ways only. The admin can lock a setting (`org-locked-note.tsx`, "Provided by your administrator"). Desktop- or browser-only rows are shown by the `when` conditions. Bulwark has **no per-row scope label**.

### 1.4 Search

- One box at the top of the nav. `/` or Ctrl+F focuses it.
- Every word of the query must start a word, in any order. CJK text matches by substring.
- A page matches by its own name, its `tabKeywords`, or one row that contains every word. Words spread across rows do not count.
- Each row is searched by label, description and synonyms. A description word must be at least 6 characters (`DESCRIPTION_MIN_WORD`).
- Results are listed under their page in the nav. Rows hidden behind Advanced get an "Advanced" badge.
- Clicking a result opens the page, reveals advanced rows if needed, scrolls to the row and flashes it (`data-search-label`).
- Plugins, installed themes and sidebar apps add their own results at run time.
- Conditional rows (`when`) count only where they are drawn.

### 1.5 Saving

- **Instant** for every preference: a zustand `set`, then local persistence, then a debounced sync (2 s).
- **Explicit Save** in editors: out-of-office, filter editor, identity/signature editor, keyword (tag) editor, calendar and address-book management dialogs. Closing an editor with changes asks "Discard changes?" with Keep editing / Discard (`use-discard-changes.tsx`).

### 1.6 Admin and team areas

- `/admin` is a **separate area** with its own sign-in (`app/(main)/admin/login`), its own shell (`components/admin/admin-shell.tsx`) and its own searchable sidebar. It reuses the settings building blocks (`SettingsSection`, `SectionNav`).
- Page list (`lib/admin/admin-nav.ts`):
  - top: Dashboard, Settings (the instance's app name, JMAP URL, login, servers, WOPI, BIMI, sender check, logging, sync), Authentication (OAuth/SSO, **Stalwart admin access**, session), Branding
  - organisation: Policy, Organisation, Signatures, Templates, Security, Sharing, Labels, Proofreading, Team mailboxes, Calendars, Notices, Devices
  - extensions: Plugins, Themes, Marketplace
  - system: Version, Telemetry, Monitoring, Logs
- This is the admin of the **webmail deployment**, not of the Stalwart server. The organisation group is the team policy layer and stays out of scope. Monitoring and Logs are the closest match to mdmail's Admin.

---

## 2. mdmail's current Settings

### 2.1 Structure

- `settings::PAGES` (`src/settings.rs:709`) defines 19 pages. Each page is built from **parts**, which are tabs of `ui/settings-schema.json` (Bulwark's schema, extracted) or sources mdmail builds itself.
- `HOME` (`settings.rs:613`) gives a setting that Bulwark shows twice exactly one page.
- `NOT_APPLICABLE` and `REMOVED_KEYS` drop rows.
- `layout()` / `regroup()` (`settings.rs:739-806`) decide the section order.
- Nav headings come from `tab_models`: Accounts / App / Mail / Apps / Maintenance.
- Page aliases (old ids) live in `PageDef.aliases`. `open_id` resolves a `page/key` deep link by row key through `catalog::deep_link`.

| Group | id | Label | Parts | Aliases |
|---|---|---|---|---|
| Accounts | `account` | Accounts | account + appearance "Multiple accounts" | — |
| Accounts | `addresses` | Addresses & signatures | addresses | identities |
| Accounts | `privacy` | **Security** | security, admin | security, admin |
| App | `general` | General | general, desktop, mailapp | desktop |
| App | `appearance` | Appearance | appearance minus Multiple accounts | — |
| App | `notifications` | Notifications | notifications | — |
| App | `accessibility` | Accessibility | accessibility | — |
| Mail | `message_list` | Message list | message_list | — |
| Mail | `reading` | Reading | reading, privacy, spam | spam |
| Mail | `composing` | Composing | composing | — |
| Mail | `retention` | Deleting & retention | retention, recover | recover |
| Mail | `rules` | Rules & auto-reply | vacation, filters | vacation, filters |
| Mail | `folders` | Folders & tags | organize | organize |
| Apps | `calendar` | Calendar | calendar, calendars | calendars |
| Apps | `contacts` | Contacts | contacts, addressbooks | addressbooks |
| Apps | `files` | Files | files | — |
| Apps | `ai` | AI Assistant | ai (only with the keystore) | — |
| Maintenance | `sync` | Sync & backup | sync | "backup & reset" |
| Maintenance | `backup` | **About & updates** | backup | about, troubleshooting |

Two existing ids conflict with Bulwark's meaning: mdmail's `privacy` is Bulwark's `security`, and mdmail's `backup` is Bulwark's `about`. See §6.

### 2.2 Scope labels

`catalog::Scopes` (`src/ui/settings_page/catalog.rs:210-300`) gives each row one of four labels:

| Label | Meaning |
|---|---|
| **This device** | Not synced. |
| **Synced** | Syncs through Inbox metadata (`settings_sync::inbox_syncs`) or Files device sync (`device_sync::preference_section`, unless that section is paused under "This device only"). |
| **This account** | Server state, or a per-account preference. |
| **Synced for this account** | Both of the above. |

- A page whose rows all agree shows one chip: "Account: <email>", "Synced · <email>" or the plain label.
- A page whose rows disagree shows "Mixed scope", and each row then carries its own chip.
- `account_page()` lists the account-only pages: `addresses | privacy | folders | rules`.
- Actions such as buttons have no scope.

### 2.3 Three saving rules

`src/ui/settings_page/commit.rs`; CHANGELOG 0.8.0.

1. **Immediate**: toggles, choices and buttons. A destructive or server action asks first.
2. **Field**: one-line text applies on blur or Enter, or when the page or view changes. A wrong value shows an error under the field and keeps the typed text (`field_error`: retention 0–3650, the sub-address delimiter, a tag name).
3. **Form**: rows of a section that has its own Save:
   - `in_form` prefixes: `server.vacation.`, `server.ident.f.`, `server.masked.new`, `server.masked.desc`, `server.rule.`, `ai.`, `tag.new`, `other-address.input`
   - new calendar, address book or folder
   - any textarea
   - Exceptions that write at once: `server.vacation.isEnabled`, `fromDate`, `toDate`.
   - Leaving Settings, quitting or switching account with an unsaved form asks Save / Discard / Cancel (`server_settings::unsaved_forms`, the `page` field of each `UnsavedForm`).

### 2.4 Search

Search finds pages you have never opened (`catalog.rs`):

- `index()` builds every page's rows once, with no account, OS or keystore.
- `extra(page)` adds section headings plus alias terms for live, server or editor rows (app passwords, two-step, masked, filters, tags…).
- `page_hit` matches the page label, `PageDef.aliases` and hard-coded **earlier names** ("Account & addresses", "Privacy & security; Password & sign-in", "Filters & out of office", "About & backup; Backup & reset").
- `row_hit` matches label, description and options, plus `row_aliases` (e.g. "Light or dark", "Tone", "Spaces", "Stalwart admin key").
- Matching is a lowercase **substring** of the whole query, not Bulwark's per-word prefix.
- Dependency notes (`dependency()`) keep a child row in place with "Available when …".

### 2.5 Every current setting, by page

Keys in backticks. `(srv)` marks server state, `(dev)` a desktop-only setting, `(md)` a setting Bulwark doesn't have.

- **Accounts**:
  - Account: Email address, Username, Account type, Mail server, Authentication (values); storage meter (srv); `hideAccountSwitcher` (md)
  - Signed-in accounts: `accounts.add`, `accounts.remove.N`, `accounts.repair.N`, `accounts.resume.N`, `accounts.remove-old`
  - Recover drafts: `recovery.restore:*` (md)
  - All mail: `all-mail:all:`, `all-mail:<folder>` (md)
  - Multiple accounts: `enableUnifiedMailbox`, `unifiedCrossAccount`, `tintListRowsByAccount`
- **Addresses & signatures**:
  - Sub-addressing: `subAddressDelimiter`
  - Your addresses (srv): list, `server.ident.new`, editor `server.ident.f.{name,email,replyTo,bcc,html}` plus signature text, Save/Cancel, primary, delete
  - My other addresses: `other-address.*` (`myOtherAddresses`) (md)
  - Reply address: `autoSelectReplyIdentity`, `replyIdentityMatch`(md)
  - Signatures: `signatureNewMailEnabled`, `signatureReplyForwardEnabled`, `signaturePosition`, `signatureSeparatorEnabled`
- **Security** (id `privacy`) (srv):
  - Change password
  - Two-step sign-in
  - App passwords
  - API keys
  - Encryption at rest
  - Public keys (S/MIME/PGP)
  - Masked addresses and Create masked address
  - Stalwart admin: `admin.key` (dev, keystore)
- **General**:
  - Dates & times: `dateFormat`, `dateLocale`, `timeFormat`, `firstDayOfWeek`
  - Starting and closing (dev): `desktop.startAtLogin`, `desktop.startMinimized`, `desktop.closeToTray`
  - Link handling (dev): `protocolOpenMode`, `mailapp.calendar` (+ `.defaults`, `.remove`), `mailapp.register`, `mailapp.unregister`
- **Appearance**:
  - `theme`
  - Text & layout: `fontSize`, `mailTextScale`, `density`, `mailLayout`, `toolbarPosition`, `showToolbarLabels`
  - Sidebar: `colorfulSidebarIcons`, `showFolderTotalCount`, `sidebarAccountHead`
  - Colour: `accent`, `accentCustom` (md)
  - Shape: `menuShadow` (md)
- **Notifications**:
  - `desktop.notificationsEnabled` (dev)
  - New mail: `emailNotificationsEnabled`, `pushNotifyInboxOnly`, `emailNotificationSound`
  - Calendar reminders: `calendarNotificationsEnabled`, `calendarNotificationSound`
  - Sound and previews: `notificationSoundChoice`, `desktop.notificationPreview` (dev)
  - `doNotDisturb`
  - Taskbar badge: `faviconUnreadBadge`, `unreadBadgeAllAccounts`
  - In-app notices: `toastDuration`
- **Accessibility**:
  - `readingWidth`, `underlineLinks`, `reduceMotion`, `singleKeyShortcuts`, `mailMinFontSize`, `mailOverrideStyles`, `mailFitWidth`
  - info rows
  - `a11y.reset`
- **Message list**:
  - `disableThreading`, `groupListByDate`, `showPreview`, `mvInboxType`, `mvUnreadSectionSize`, `emailsPerPage`, `tintListRowsByTag`, `showVerificationCodes`, `showAttachmentChips`, `showTagChips`
  - Quick actions: `showRowActionButton`, `hoverAction:*`, `hoverActionsMode`, `hoverActionsCorner`, `unreadCountStyle`
  - Search: `searchDefaultScope`, `clearSearchOnFolderChange`
- **Reading**:
  - Opening: `markAsReadDelay`, `returnToListAfterAction`
  - Display: `mailViewMode`, `messageSpacing`, `plainTextFont`, `emailAlwaysLightMode`
  - Attachments: `mailAttachmentAction`, `attachmentImagePreviewsEnabled`, `hideInlineImageAttachments`
  - Remote content: `externalContentPolicy`, `trustedSenders` / `trusted.bookText`, `trustedSendersAddressBook`
  - Read receipts: `readReceiptResponse`
  - Sender pictures: `senderFavicons`, `gravatarAvatars`, `avatars.refresh`, `showAvatarsInJunk`
  - Spam score: `spam.showClean` (md)
- **Composing**:
  - Writing: `plainTextMode`, `smartGreetingsEnabled`(md), `writingLanguage`, `spellCheck`
  - Replying: `defaultReplyMode`(md), `replyUnderMessage`, `quickReplyEnabled`
  - Before sending: `sendDelaySeconds`, `sendConfirmation`, `attachmentReminderEnabled`, `emptySubjectWarningEnabled`, `placeholderWarningEnabled`, `requestReadReceiptDefault`
- **Deleting & retention**:
  - `deleteAction`, `archiveMode`, `confirmDelete`, `confirmArchive`, `confirmBulkDelete`, `permanentlyDeleteJunk`, `retentionTrashDays`(md), `retentionJunkDays`(md)
  - Recover deleted items (srv)
- **Rules & auto-reply**:
  - Out of office (srv): `server.vacation.isEnabled`, audience, `fromDate`, `toDate`, `subject`, `textBody`, `htmlBody`, template preview and `useTemplate`
  - Forward while away: `forwardEnabled`, `forwardTo`, `forwardKeep`
  - Filters (srv): list, editor `server.rule.*`, delete, `server.rule.reload`
  - Script: `server.sieve.text`
- **Folders & tags**:
  - Your folders (srv): new, rename, delete, `folder.subscribe:*`, `folder.icon:*`, `folder.counter:*`
  - Standard folder roles: `folder.role:*`
  - Email tags: `nestedTags`, `tag.rename:*`, colour, delete, `tag.new.{name,colour,create}`
- **Calendar**:
  - Views: `calendarViewMode`, `calendarDayStartHour`, `calendarLimitHours`, `calendarDayEndHour`, `showWeekNumbers`, `showTimeInMonthView`, `calendarMonthTimedEvents`, `calendarTintedEvents`, `calendarFreeScroll`, `calendarHoverPreview`
  - Working days: `calendarHideNonWorkingDays`, `workday:*`
  - Birthdays & tasks: `showBirthdayCalendar`, `enableCalendarTasks`, `showTasksOnCalendar`
  - Calendars (srv): `server.cal.*`
- **Contacts**:
  - `groupContactsByLetter`, `sortContactsByLastName`, `contacts.import`, `contacts.export`
  - Address books (srv): `server.book.*`
- **Files**:
  - Display and Icons and Behaviour: `files:defaultViewMode`, `files:defaultSortKey`, `files:defaultSortDir`, `files:showIcons`, `files:coloredIcons`, `files:showThumbnails`, `files:showHiddenFiles`
  - Messages saved as files: `filenameSpaceReplacement`, `filenameLowercase`, `filenameStripDiacritics`, `filenameCollapseSeparators`, `postExportAction`
- **AI Assistant** (md, keystore only), three tabs:
  - Connections: add, name, address, key, model, Claude path, test, default, remove
  - Assistant: `ai.visible`, `ai.actions`, `ai.lang`, `ai.effort`, instructions, prompts
  - Memory & history: memory switch, notes, chat history
- **Sync & backup**:
  - Device sync (md): `deviceSync.enabled`, `.status`, `.account`, `.refresh`, `.passphrase`, `.unlock`, `.rotate`
  - Devices list
  - This device only: `deviceSync.only.{preferences,mail,calendar,assistant,history,search,compose,mcp,keys}`
  - `settingsSyncDisabled` (Inbox settings sync)
  - Backup: `backup.export`, `backup.import`
- **About & updates** (id `backup`):
  - Fix problems: `cache.refresh`, `settings.retry`, `backup.reset`
  - Updates (dev): `desktop.update.{check,download,restart,later}` or the unix button, `desktop.autoUpdate`
  - About

### 2.6 mdmail-only settings that need a home

| Feature | Settings |
|---|---|
| Tray and startup | `desktop.startAtLogin`, `.startMinimized`, `.closeToTray` |
| System notifications | `desktop.notificationsEnabled`, `.notificationPreview` |
| Updater | `desktop.update.*`, `desktop.autoUpdate`; a note outside the default profile |
| Device sync | the whole section |
| AI Assistant | the whole page |
| Stalwart admin key | `admin.key` |
| Link handling | the `mailapp.*` rows |
| Look | accent colour, menu shadow |
| Mail rules of mdmail's own | retention days, spam score, My other addresses, All mail view, Recover drafts, smart greetings, default reply mode, Gravatar, folder icons and counters |

**Profiles** have no Settings row. A profile is a launch option, and the only profile-aware row is the Updates note. That stays as it is.

---

## 3. Target structure

The target uses Bulwark's ids, order, groups and labels, adapted for a single-user desktop app. It keeps mdmail's own form (`mdshared_ui::settings::Form`, nav rows, chips) and copies no web styling.

Nav headings: drop "Accounts / App / Maintenance". Only **Mail** and **Apps** get headings, with a rule before Mail, before Apps and before the bottom group. Page ids are Bulwark's.

| # | Group | id (new) | Label | Sections, in order | Gate (hide the nav row; search still finds it and explains why; a page that signing in again would fix stays visible with a "Sign in again" button instead) |
|---|---|---|---|---|---|
| 1 | top | `account` | Account | Account (values, storage) · Email addresses (Your addresses editor, My other addresses, Sub-addressing) · Signed-in accounts (+ Recover drafts) · Multiple accounts (Unified mailbox, Across all accounts, Tell accounts apart, All mail view) | always |
| 2 | top | `security` | Password & sign-in | Account security (Change password, Two-step sign-in, App passwords, API keys) · Encryption (Encryption at rest, Public keys) · Masked addresses (+ Create) · Stalwart admin (Admin API key) | Stalwart management capability. Otherwise the page stays in the navigation and shows its "not available" note ("sign in again" with a "Sign in again" button when the cause is a missing OAuth scope); it is not hidden, because the admin key lives here. On Stalwart v1.2.4 the capability is missing only for an OAuth session without the security, settings or full scope (`stalwart/crates/jmap/src/api/session.rs:223-236@v1.2.4`), so the note should say "sign in again". Masked addresses, public keys and encryption at rest also need the `settings` scope (`stalwart/crates/common/src/auth/oauth/scope.rs:504-519@v1.2.4`). The Stalwart admin key is a local credential and must not be hidden with the rest |
| 3 | top | `privacy` | Privacy & security | Images & external content (Remote content, Trusted senders, Sync with address book) · Read receipts (Ask for a read receipt, Respond to read-receipt requests) · Sender pictures (Show sender logos, Gravatar photos, Refresh, in Spam) | always |
| 4 | top | `notifications` | Notifications | Do not disturb · New mail · Calendar notifications · Sound · On this computer (Show system notifications, Show the message in notifications) · Unread badge (in New mail, as Bulwark) | always |
| 5 | top | `general` | General | Language, region & time → kept as "Dates & times" (date format, region, time format, first day) | always |
| 6 | top | `desktop` | Desktop app | Starting and closing (Start at sign-in, Start in the tray, Keep running in the tray) · Mail links and files (How links open, mailto, calendar links) | always (the app is always the desktop app) |
| 7 | top | `appearance` | Appearance | Light or dark (Theme) · Colour (Accent, Custom colour) · Text & motion (Density) · Layout (Mail layout, Toolbar position, Show toolbar labels) · Sidebar (Colourful icons, Total count, Account header, Hide account switcher) · Shape (Menu shadow) | always |
| 8 | top | `accessibility` | Accessibility | Text and reading (Text size, Plain text mail font, Reading width) · Colour and contrast (Underline links) · Motion (Reduce motion) · Keyboard and focus (Single-key shortcuts) · Pointer and touch (Actions button on each message) · Mail (Show messages as, Message text size, Smallest text, Use my font and colours, Fit wide messages) · Timing and mistakes (Notification duration, Confirm before sending, Confirm before deleting, Confirm before archiving) · Alerts and distractions (Unread counts) · Reset | always |
| 9 | Mail | `message_list` | Message list | Display (as today) · Quick actions (hover actions, placement, corner) · Deleting & archiving (Delete action, Archive in, Confirm before deleting several, Permanently delete Spam, Trash/Spam retention) · Loading & search (Emails per page, Search in, Clear search) | always |
| 10 | Mail | `reading` | Reading | Opening messages · Message display (Spacing, Always light, Spam score) · Attachments · Downloads (filename rules, After export) | always |
| 11 | Mail | `composing` | Composing | Writing (Plain text only, Suggest greetings) · Proofreading (Underline misspelled words, Writing language) · Replying (Default reply mode, Replies under the message, Quick reply, Reply from the address it was sent to, Received address matching, Signature position / new mail / replies / delimiter) · Before sending (Undo send, Attachment reminder, Empty subject, Placeholder) | always |
| 12 | Mail | `organize` | Folders & tags | Your folders · Standard folder roles · Email tags | always |
| 13 | Mail | `filters` | Filters | Email filters (list, editor) · Script (raw Sieve) | Sieve capability |
| 14 | Mail | `vacation` | Out of office | Out of office · Message · Forward while away · Template preview | VacationResponse capability, or a Sieve vacation script |
| 15 | Mail | `recovery` | Recover deleted items | the list | the server supports recovery (what `recover` probes today). On v1.2.4 that needs a valid Enterprise licence (hide the row without it), and a password or app-password session (with an OAuth session, keep the page visible with a "Sign in again" button, owner 2026-12-09): no OAuth scope except `full` allows `sysArchivedItem*` (`stalwart/crates/common/src/auth/oauth/scope.rs:236-520@v1.2.4`), and mdmail never asks for `full` |
| 16 | Apps | `calendar` | Calendar | Calendar settings (Views, Working days, Birthdays & tasks) · Calendar management (Calendars) | calendars capability |
| 17 | Apps | `contacts` | Contacts | Contact list (group, sort, import, export) · Address books | contacts capability |
| 18 | Apps | `files` | Files | Display · Icons · Behaviour (Show hidden files) | Files capability |
| 19 | Apps | `ai` | AI Assistant | Connections · Assistant · Memory & history (tabs unchanged) | keystore (as now) |
| 20 | bottom | `backup` | Backup & sync | Settings backup (Export, Import, Settings sync) · Sync between devices (device sync rows, Devices, This device only) | always |
| 21 | bottom | `troubleshooting` | Troubleshooting | Fix problems (Refresh cached data, Save settings again, Reset settings) | always listed. mdmail has no Advanced switch (§5) |
| 22 | bottom | `about` | About & updates | About · Updates | always |

Placement decisions:

- **AI Assistant** sits in Apps where Bulwark lists Add-ons. Plugins are cut, so the slot is free and it is the nearest equivalent.
- **"Backup & sync"** differs from Bulwark's "Backup & import" on purpose. mdmail has no mail import or export on that page, and device sync is the bigger part of it. Search keeps "Backup & import", "Backup & reset" and "Sync & backup" as earlier names.
- **Signatures**: the signature *text* stays in the identity editor (Account > Email addresses), as today. The signature switches move to Composing > Replying, as in Bulwark. This splits "Addresses & signatures", the same way Bulwark does.
- **Accessibility homes**: Bulwark puts Text size, Message text size, Show messages as, Plain text mail font, Actions button, Unread counts, Notification duration and the three Confirm rows on Accessibility. Following that moves 10 settings out of Appearance, Reading, Message list, Notifications, Composing and Deleting. The owner decided this on 2026-12-09 (follow Bulwark). The alternative keeps mdmail's current `HOME` entries and only renames pages and sections. The table in §4 follows Bulwark, with the alternative in the "keep" column.

### 3.1 Admin: keep it a separate area

**Decision: Admin stays its own rail view and does not become Settings pages.**

- **Bulwark does the same.** `/admin` has its own shell, sign-in, sidebar groups and search. It reuses only the section, jump-row and search building blocks. User Settings has no admin pages.
- **The content differs.** mdmail's Admin (`src/admin.rs`, `src/ui/admin_page.rs`, `src/ui/window/admin_view.rs`) is read-mostly server data: dashboard charts and wide management tables (Accounts, Domains, Delivery queue, DMARC reports, Logs, Tasks, Cluster, Actions). These are not preferences. They need table widths and the dashboard layout, not the settings form. "Admin writes" are cut (FEATURE-CUT), so nothing in Admin is a setting to save.
- **The scope differs.** Admin is server-wide, while Settings is about this user and device. Mixing them would break the scope chips: a fifth "Server" scope would be needed.

What changes, to mirror Bulwark's admin shell:

1. **Sidebar groups with headings**, like `admin-nav.ts`:
   - top: Dashboard
   - Server: Accounts, Domains, Delivery queue, DMARC reports, Cluster
   - Operations: Tasks, Actions
   - System: Monitoring (the dashboard metric tabs: Network, Delivery, Security, Message authentication, Encryption…), Logs
   - The dashboard's metric tabs become "Monitoring", which is Bulwark's name. "Dashboard" keeps the Overview cards.
   - **Deviation (lane 13, owner rule "match Bulwark's naming")**: Bulwark 1.22.2 `admin-nav.ts` labels the top page "Overview", so the visible label stays "Overview" (sidebar id `dashboard`; `overview` and `dashboard` both open it).
2. **A search box over pages and sections**, using the same matcher as Settings (§5), with per-section keywords like `AdminSectionDef.keywords`.
3. **A page header with a description line** (Bulwark's `AdminPageHeader`), plus SectionNav chips where a page has sub-tabs (`admin::subs`).
4. **The admin key keeps one home in Settings**: Password & sign-in > **Stalwart admin**. Bulwark ties Stalwart admin access to Authentication. It is a credential for this account's server and is kept in the OS keystore. Search aliases: "admin", "Stalwart admin", "admin access token". The Admin view's empty state links there.

---

## 4. Mapping table: every current setting to its new page and group

"Keep" gives the alternative the owner did not choose (Accessibility moves decided 2026-12-09); kept for reference.

| Current page › group | Setting (key) | New page › group | Note |
|---|---|---|---|
| Accounts › Account | Email address, Username, Account type, Mail server, Authentication | Account › Account | values |
| Accounts › Account | storage meter (srv) | Account › Account | Bulwark "Storage usage" |
| Accounts › Account | `hideAccountSwitcher` | Appearance › Sidebar | Bulwark has the account switcher on Appearance › Sidebar. Keep: Account |
| Accounts › Signed-in accounts | `accounts.add/remove/repair/resume`, `accounts.remove-old` | Account › Signed-in accounts | Bulwark "Logged-in accounts" and Sign out |
| Accounts › Recover drafts | `recovery.restore:*` | Account › Signed-in accounts (sub-section "Recover drafts") | md |
| Accounts › All mail | `all-mail:all:`, `all-mail:<f>` | Account › Multiple accounts | md |
| Accounts › Multiple accounts | `enableUnifiedMailbox`, `unifiedCrossAccount`, `tintListRowsByAccount` | Account › Multiple accounts | |
| Addresses › Sub-addressing | `subAddressDelimiter` | Account › Email addresses | Field rule |
| Addresses › Your addresses | identity list and editor `server.ident.*` | Account › Email addresses | Form rule; the `UnsavedForm.page` changes |
| Addresses › My other addresses | `other-address.*` | Account › Email addresses | md |
| Addresses › Reply address | `autoSelectReplyIdentity`, `replyIdentityMatch` | Composing › Replying | Bulwark "Reply from the address it was sent to" |
| Addresses › Signatures | `signatureNewMailEnabled`, `signatureReplyForwardEnabled`, `signaturePosition`, `signatureSeparatorEnabled` | Composing › Replying | as Bulwark |
| Security (`privacy`) | Change password, Two-step, App passwords, API keys | Password & sign-in (`security`) › Account security | srv |
| Security | Encryption at rest, Public keys | Password & sign-in › Encryption | |
| Security | Masked addresses, Create masked address | Password & sign-in › Masked addresses | Bulwark puts these here too |
| Security › Stalwart admin | `admin.key` | Password & sign-in › Stalwart admin | see §3.1 |
| General › Dates & times | `dateFormat`, `dateLocale`, `timeFormat`, `firstDayOfWeek` | General › Dates & times | |
| General › Starting and closing | `desktop.startAtLogin`, `desktop.startMinimized`, `desktop.closeToTray` | Desktop app › Starting and closing | dependency note unchanged |
| General › Link handling | `protocolOpenMode`, `mailapp.calendar(.defaults/.remove)`, `mailapp.register`, `mailapp.unregister` | Desktop app › Mail links and files | Bulwark "Default mail app" |
| Appearance › Theme | `theme` | Appearance › Light or dark | heading renamed as Bulwark |
| Appearance › Text & layout | `fontSize` | Accessibility › Text and reading | Keep: Appearance |
| Appearance › Text & layout | `mailTextScale` | Accessibility › Mail | Keep: Appearance |
| Appearance › Text & layout | `density` | Appearance › Text & motion | |
| Appearance › Text & layout | `mailLayout`, `toolbarPosition`, `showToolbarLabels` | Appearance › Layout | |
| Appearance › Sidebar | `colorfulSidebarIcons`, `showFolderTotalCount`, `sidebarAccountHead` | Appearance › Sidebar | |
| Appearance › Colour | `accent`, `accentCustom` | Appearance › Colour | md (stands in for Themes) |
| Appearance › Shape | `menuShadow` | Appearance › Shape | md |
| Notifications › Notifications | `desktop.notificationsEnabled` | Notifications › On this computer | Bulwark's desktop section |
| Notifications › New mail | `emailNotificationsEnabled`, `pushNotifyInboxOnly`, `emailNotificationSound` | Notifications › New mail | |
| Notifications › Calendar reminders | `calendarNotificationsEnabled`, `calendarNotificationSound` | Notifications › Calendar notifications | heading as Bulwark |
| Notifications › Sound and previews | `notificationSoundChoice` | Notifications › Sound | |
| Notifications › Sound and previews | `desktop.notificationPreview` | Notifications › On this computer | |
| Notifications › Do not disturb | `doNotDisturb` | Notifications › Do not disturb (first) | Bulwark puts it at the top |
| Notifications › Taskbar badge | `faviconUnreadBadge`, `unreadBadgeAllAccounts` | Notifications › New mail | as Bulwark |
| Notifications › In-app notices | `toastDuration` | Accessibility › Timing and mistakes | Keep: Notifications |
| Accessibility | `readingWidth` | Accessibility › Text and reading | |
| Accessibility | `underlineLinks` | Accessibility › Colour and contrast | |
| Accessibility | `reduceMotion` | Accessibility › Motion | |
| Accessibility | `singleKeyShortcuts` | Accessibility › Keyboard and focus | |
| Accessibility | `mailMinFontSize`, `mailOverrideStyles`, `mailFitWidth` | Accessibility › Mail | |
| Accessibility | `a11y.reset` | Accessibility › Reset | `a11y::reset_keys()` must match the new page contents (it is page-scoped since 0.7.0) |
| Accessibility | info rows ("Density and toolbar labels", …) | drop | "link rows not built" rule (ROADMAP); never drawn; search aliases for their words are a separate task |
| Message list › Message list | `disableThreading`, `groupListByDate`, `showPreview`, `tintListRowsByTag`, `showVerificationCodes`, `showAttachmentChips`, `showTagChips`, `mvInboxType`, `mvUnreadSectionSize` | Message list › Display | |
| Message list › Message list | `emailsPerPage` | Message list › Loading & search | as Bulwark |
| Message list › Quick actions | `hoverAction:*`, `hoverActionsMode`, `hoverActionsCorner` | Message list › Quick actions | |
| Message list › Quick actions | `showRowActionButton` | Accessibility › Pointer and touch | Keep: Message list |
| Message list › Quick actions | `unreadCountStyle` | Accessibility › Alerts and distractions | Keep: Message list |
| Message list › Search | `searchDefaultScope`, `clearSearchOnFolderChange` | Message list › Loading & search | |
| Reading › Opening | `markAsReadDelay`, `returnToListAfterAction` | Reading › Opening messages | |
| Reading › Display | `mailViewMode` | Accessibility › Mail ("Show messages as") | Keep: Reading |
| Reading › Display | `plainTextFont` | Accessibility › Text and reading | Keep: Reading |
| Reading › Display | `messageSpacing`, `emailAlwaysLightMode` | Reading › Message display | |
| Reading › Attachments | `mailAttachmentAction`, `attachmentImagePreviewsEnabled`, `hideInlineImageAttachments` | Reading › Attachments | |
| Reading › Remote content | `externalContentPolicy`, `trustedSenders` / `trusted.bookText`, `trustedSendersAddressBook` | Privacy & security › Images & external content | the textarea keeps the Form rule |
| Reading › Read receipts | `readReceiptResponse` | Privacy & security › Read receipts | |
| Reading › Sender pictures | `senderFavicons`, `gravatarAvatars`, `avatars.refresh`, `showAvatarsInJunk` | Privacy & security › Sender pictures | |
| Reading › Spam score | `spam.showClean` | Reading › Message display | md |
| Composing › Writing | `plainTextMode`, `smartGreetingsEnabled` | Composing › Writing | |
| Composing › Writing | `spellCheck`, `writingLanguage` | Composing › Proofreading | Bulwark section name |
| Composing › Replying | `defaultReplyMode`, `replyUnderMessage`, `quickReplyEnabled` | Composing › Replying | |
| Composing › Before sending | `sendDelaySeconds`, `attachmentReminderEnabled`, `emptySubjectWarningEnabled`, `placeholderWarningEnabled` | Composing › Before sending | |
| Composing › Before sending | `sendConfirmation` | Accessibility › Timing and mistakes | Keep: Composing |
| Composing › Before sending | `requestReadReceiptDefault` | Privacy & security › Read receipts | as Bulwark |
| Deleting & retention | `deleteAction`, `archiveMode`, `confirmBulkDelete`, `permanentlyDeleteJunk` | Message list › Deleting & archiving | |
| Deleting & retention | `retentionTrashDays`, `retentionJunkDays` | Message list › Deleting & archiving | md; Field rule and error unchanged |
| Deleting & retention | `confirmDelete`, `confirmArchive` | Accessibility › Timing and mistakes | Keep: Message list › Deleting & archiving |
| Deleting & retention › Recover | Recover deleted items (srv) | Recover deleted items (`recovery`) | own page, gated |
| Rules › Out of office | `server.vacation.*` (all) | Out of office (`vacation`) | Form rule; `UnsavedForm.page` changes |
| Rules › Forward while away | `forwardEnabled`, `forwardTo`, `forwardKeep` | Out of office › Forwarding | heading as Bulwark |
| Rules › Filters | `server.rule.*`, list, reload | Filters (`filters`) › Email filters | |
| Rules › Script | `server.sieve.text` | Filters › Script | Bulwark: "Raw Sieve editor" |
| Folders & tags | all folder, role and tag rows | Folders & tags (`organize`) | the id changes from `folders` |
| Calendar | all rows + `server.cal.*` | Calendar | headings: "Calendar settings" (Views, Working days, Birthdays & tasks as sub-groups), "Calendar management" |
| Contacts | all rows + `server.book.*` | Contacts | |
| Files › Display, Icons, Behaviour | `files:*` | Files | |
| Files › Messages saved as files | `filenameSpaceReplacement`, `filenameLowercase`, `filenameStripDiacritics`, `filenameCollapseSeparators`, `postExportAction` | Reading › Downloads | as Bulwark |
| AI Assistant | all `ai.*`, memory, history | AI Assistant (Apps, last) | unchanged |
| Sync & backup › Device sync | `deviceSync.*` (all), Devices, This device only | Backup & sync › Sync between devices | |
| Sync & backup | `settingsSyncDisabled` | Backup & sync › Settings backup | Bulwark keeps it beside Export/Import |
| Sync & backup › Backup | `backup.export`, `backup.import` | Backup & sync › Settings backup | |
| About & updates › Fix problems | `cache.refresh`, `settings.retry`, `backup.reset` | Troubleshooting › Fix problems | |
| About & updates › Updates | `desktop.update.*`, `desktop.autoUpdate`, profile note | About & updates › Updates | |
| About & updates › About | version line | About & updates › About (first) | Bulwark order: About, then Updates |
| Admin view | dashboard, management pages | **stays the Admin view**, regrouped (§3.1) | not Settings |

### 4.1 Drop or merge

- **Merged into Message list**: Deleting & retention.
- **Split into its own pages**: Rules & auto-reply becomes Filters and Out of office. Recovery gets its own page.
- **Dissolved**: Addresses & signatures. Identities go to Account; reply address and signatures go to Composing.
- **Split**: General gives Desktop app its own page. About & updates gives Troubleshooting its own page.
- **Dropped**: the Accessibility info rows that only point to other pages ("Density and toolbar labels", "Theme and colour mode", "Light background for messages", "Hover and swipe actions", "Event previews in the calendar", "Conversations and preview lines", "Marking mail as read", "Warnings before sending", "Asking before deleting several messages", "Do not disturb", "Sounds and the unread badge"). Check whether they are still drawn (`own_rows` / `schema_rows_in` keep only keyed rows plus a few "info" labels). Their words move into search aliases, so "warnings before sending" still finds Composing › Before sending.
- **Ignored schema leftovers**: `general` "Default apps / Open email links" (browser-only), `notifications` "Notifications when closed / Registered devices", the `privacy` schema tab's "Notifications" section, `appearance` "Provided by your administrator", `contacts` "Categories" (not built). Make sure none of them comes back as an empty heading when sections move.
- **Nav headings "Accounts / App / Maintenance"**: replaced with no heading for top and bottom, and "Mail" / "Apps" in between.

### 4.2 Settings Bulwark has that mdmail lacks

Flagged only, not designed. Items marked cut or archived are noted as such.

- **Account**: one account-level "Your name" (mdmail has it per identity); Account archive.
- **Password & sign-in**:
  - Other apps and devices (Stalwart sessions/devices; the server side is `x:OAuthGrant`, user default and the security scope in v1.2.4)
  - "Use your mail in other apps" (IMAP/SMTP/CalDAV/CardDAV setup details): implemented (`src/mail_apps.rs`)
  - Link the mobile app (N/A)
- **Privacy & security**: Request delivery notifications by default (DSN; done in wave4/parity-smalls); App lock (cut); usage info and crash reports (N/A).
- **Notifications**: scheduled quiet hours; flash taskbar / bounce Dock on new mail; "With the window closed" as a separate switch (closeToTray covers it).
- **General**: Language, Time zone (cut); Getting started tour (cut).
- **Desktop app**:
  - Open again after a restart
  - Reopen windows at start
  - Always show the menu bar
  - Global "Show the app" shortcut
  - Quick compose
  - Windows-per-message (pop-outs cut)
- **Appearance**: Themes gallery and import (deferred), Interface layout (cut), Compose button placement (deferred), Printing / print style (archived O), Pro (cut).
- **Accessibility**: Presets, quick button, Font, fine spacing (archived M), Reading mask, Contrast and colour-blind (archived N), Pause animated images, Focus outline, Large targets and pointer, Open on hover, Wider scrollbars, Read aloud, compose font and size, Visual alerts, screen-reader announcements, Simple mode (most removed on 2026-12-02).
- **Message list**: Message list order and Apply to all folders (cut); swipe (cut).
- **Reading**: Mark as read after replying or forwarding; Always collapse quoted text; Double-click opens a window (cut).
- **Composing**: Quoted text in replies (reply quote mode); Archive after replying; @mentions (archived J); Templates (restored from archived P, 2026-12-09); grammar proofreading (deferred); RTL (cut).
- **Folders & tags**: Hide unsubscribed folders; Shared tags (team).
- **Calendar**: Default event length; Show invitations from mail (archived D); free/busy (team); Import calendar and Subscribe to a calendar as Settings rows (they exist inside Calendar).
- **Contacts**: Categories; Show the directory (archived R).
- **Backup**: Import mail, Export all mail (mbox/eml).
- **Troubleshooting**: Debug mode, Developer tools.
- **About**: Update channel (stable/beta). Hub and the self-updater would need it; see Hub COMPLIANCE before adding it.
- **Shell**: the "Show advanced settings" switch and the Advanced badge; the SectionNav jump chips.

---

## 5. Search, scope labels and saving rules

### 5.1 Search

- **Keep** mdmail's catalog: it can find pages that have never been opened. Move the `extra()` entries to the new page ids:
  - `privacy` entries → `security`
  - `rules` → split between `filters` and `vacation`
  - `retention` "Recover deleted items" → `recovery`
  - `addresses` → `account`
  - `folders` → `organize`
- **Adopt Bulwark's matcher.** Every word of the query must start a word, in any order. A row matches only when it contains all the words; words spread over rows don't count. A description word must be at least 6 characters.
  - Today's substring match finds "ail" in "Email". Moving to word-prefix matching is a behaviour change, so the existing search tests must be updated on purpose.
  - Do this as its own lane: the ordering of results changes.
- **Earlier names** (`page_hit`): replace the hard-coded strings with an `earlier_names` field on `PageDef`, listing every label this release retires:

  | Page | Earlier names |
  |---|---|
  | Account | "Accounts", "Addresses & signatures", "Account & addresses" |
  | Password & sign-in | "Security" |
  | Privacy & security | "Remote content" |
  | Message list | "Deleting & retention" |
  | Filters | "Rules & auto-reply", "Rules" |
  | Out of office | "Rules & auto-reply", "auto-reply", "vacation" |
  | Desktop app | "General" (startup) |
  | Backup & sync | "Sync & backup", "Backup & import", "Backup & reset" |
  | Troubleshooting | "About & updates" |
  | About & updates | "About & backup" |

- **Row aliases** (`row_aliases`): add Bulwark's synonyms for moved rows: "dark mode", "tray", "autostart", "default app", "2FA", "password", "vacation", "DSN", "block images", "threads", "reading pane".
- **SectionNav**: scrapped by the owner (2026-12-09). mdmail Settings has no jump chips; do not propose them again.

### 5.2 Scope labels

- Keep "This device / Synced / This account / Synced for this account" and the page-level chip. Bulwark has none; this is mdmail's honest version of its sync story.
- Update `catalog::account_page()` to the new account-only pages: `security`, `organize`, `filters`, `vacation`, `recovery`.
- `account` becomes **mixed** because it holds account rows plus `hideAccountSwitcher` (Device) and Unified mailbox (Device or Synced).
- `privacy` (new) is mixed: `externalContentPolicy` is Synced, `trusted.bookText` is Account.

### 5.3 Saving rules

- No change. All three rules are keyed by row key, not page (`commit::in_form`), so they move with the rows.
- What changes is `UnsavedForm.page` in `server_settings.rs:1541-1547`:
  - out-of-office → `page::VACATION`
  - address editor → `page::ACCOUNT`
- The "leave with unsaved form" flow (`settings_page.rs:809-855`) reopens `form.page`, so the ids must be right.

---

## 6. Migration risk

1. **Ids that change meaning** (highest risk):
   - Today `privacy` = Security and `backup` = About & updates.
   - In the target, `privacy` = Privacy & security (remote content) and `backup` = Backup & sync.
   - An old id cannot simply alias to its old page. Callers in production code use constants (`page::PRIVACY`, `page::BACKUP` in `settings_view.rs:715, 855` for the updater and cache rows). Re-point them to `page::ABOUT` and `page::TROUBLESHOOTING`.
   - `open_id("privacy/<key>")` and `open_id("backup/<key>")` already route by row key (`catalog::deep_link`), so keyed deep links survive.
   - A bare `privacy` from the command palette (`settings:<id>`) or from the `AccountChange::Switch { settings_tab }` hand-over is built from the live tab list, so it is always a current id.
   - Tests that call `open_id("privacy")` expecting security rows must change: `settings_page.rs:2761, 2833, 2861, 2929, 3325, 3340`.
2. **Aliases** (`PageDef.aliases`), to keep `open_id` and the automation working:

   | New id | Aliases |
   |---|---|
   | `account` | `addresses`, `identities` |
   | `security` | `admin` (the key row) |
   | `organize` | `folders` |
   | `message_list` | `retention` |
   | `desktop` | (no longer an alias of `general`) |
   | `filters` | `rules` |
   | `recovery` | `recover` |
   | `backup` | `sync` |
   | `about` | (no longer an alias of `backup`) |
   | `troubleshooting` | (no longer an alias of `backup`) |
   | `calendar`, `contacts` | keep `calendars`, `addressbooks` |

   - `rules` can only alias one page. Pick Filters, and let a keyed link (`rules/server.vacation.isEnabled`) route to Out of office by key.
   - The settings view's own `"rules"` literal (`settings_view.rs:543-562`, the filter reload worker, `sp::server_parts("rules")`) must become `filters`.
   - `SERVER_PARTS` (`settings_page.rs:141`) is keyed by source tab, not page, and does not change.
3. **Deep links by label**: `catalog::deep_link` fixed entries point at `("reading", "Remote content")`, `("reading", "Trusted senders")` and `("retention", "Recover deleted items")`. Move them to `privacy` and `recovery`.
4. **Search "earlier names"**: `page_hit` has hard-coded strings per old id. Port them to the new ids (§5.1) or "privacy" stops matching. Note the special case `if id == "privacy" && q == "privacy" { return false; }` exists **because** today's privacy page is Security. Remove it after the swap.
5. **Tests to update**:
   - `src/settings_wiring_tests.rs`:
     - `the_pages_are_few_and_none_is_empty` asserts `PAGES.len() <= 19`; the target has 22, so the guard must change in the same lane (Fable keeps 18-19 pages instead: F63, a design point for the owner). It also opens `admin` expecting no key row: keep that alias.
     - `the_old_page_ids_open_their_new_page_and_search_finds_rows_there` has a table of old → new ids (`security→privacy`, `vacation→rules`, `about→backup`, `desktop→general`, `spam→reading`…); all rows change. Its searches change too: "start when you sign in" → `desktop`; "trash retention" → `message_list`; "out of office" → `vacation`.
     - `every_setting_has_one_page` keeps working once `HOME` is updated.
   - `catalog.rs` tests: `scopes_distinguish_inbox_sync_files_sync_and_server_rows` asserts `page("privacy", [server.sec.app.create])` = "Account: …"; it becomes `security`. `settings_copy_uses_plain_platform_neutral_wording` walks every page's subtitle.
   - `settings_page.rs` tests use `open_id` with old ids (the list above, plus `addresses`, `folders`, `vacation`, `organize`, `sync`). `settings_view.rs` tests: 1883 (`retention`), 2033 (`about` "is the old name of the page the updater's row is on"), 2053 (`addresses`).
   - `server_settings.rs:2588, 2610` assert `UnsavedForm.page`.
   - `palette.rs:425` fixture is unaffected.
   - Mockup and automation dumps (`docs/mockups`, the background demo's Settings dump referenced in ROADMAP) will drift; regenerate them.
6. **Persisted state**: the open page is **not** persisted across restarts (only handed over at an account switch, in memory), so no stored id migration is needed. Saved preference keys do not change: rows move, keys stay. Settings export and import, Inbox sync and device sync are unaffected.
7. **`HOME` and `layout()` consistency**: the moved rows need `HOME` updates. The new homes are `accessibility` for fontSize, mailTextScale, plainTextFont, mailViewMode, sendConfirmation, toastDuration, showRowActionButton, unreadCountStyle, confirmDelete and confirmArchive; `composing` for the signature and reply-identity rows; `message_list` for the deleting rows. `regroup()` keeps unnamed rows under their old heading, so a forgotten key shows up in the wrong section instead of disappearing. Add a test that every section label is in the page's spec.
8. **Dependencies** (`catalog::dependency`): parents and children must stay on one page.
   - `signaturePosition` and `signatureSeparatorEnabled` move with the signature toggles to Composing: fine.
   - `replyIdentityMatch` moves with `autoSelectReplyIdentity`: fine.
   - `unreadBadgeAllAccounts` moves with `faviconUnreadBadge`: fine.
   - `desktop.startMinimized` moves with `startAtLogin`: fine.
   - `all-mail:*` stays with `enableUnifiedMailbox`: fine.
   - **Check**: `TONE_KEY` and `PREVIEW_KEY` depend on `DEVICE_KEY`. If Tone stays in "Sound" and the device switch moves to "On this computer", the child sits in another section of the same page. That works, but it reads oddly. Put the device switch first in "On this computer" and move Tone there too, or drop that dependency for Tone.

---

## 7. Staged implementation: lanes

Each lane builds and passes tests on its own. S is about half a day, M one to two days. Do them in this order; lanes on the same line can run in parallel.

| # | Lane | Size | Touches |
|---|---|---|---|
| L1 | **Done 2026-12-09 (branch `settings/lane1-ids`).** Constants for every page and target id (incl. `MESSAGE_LIST`, `RETENTION`), no page id typed as a string outside tests in `settings_page.rs`, `catalog.rs`, `settings_view.rs` (F67), `earlier_names` replaces `page_hit`'s hard-coded strings, test `page_ids_are_constants_and_labels_follow_bulwark`. `server_settings.rs`/`app.rs` literals are source-tab ids, not page ids, and stay. **Page ids and labels, no moves.** Add `page::{SECURITY, DESKTOP, ORGANIZE, FILTERS, VACATION, RECOVERY, TROUBLESHOOTING, ABOUT}`. Rename the labels: Security → Password & sign-in, Accounts → Account, Sync & backup → Backup & sync. Change the nav headings to none / Mail / Apps / none. Add the `earlier_names` field and port `page_hit`. Update the subtitles and `tab_icon`. | S | `src/settings.rs` (`page`, `PAGES`, `tab_models`), `src/ui/settings_page.rs` (`subtitle`, `tab_icon`), `src/ui/settings_page/catalog.rs` (`page_hit`), `settings_wiring_tests.rs` |
| L2 | **Done 2026-12-09 (branch `settings/lane2-ids`).** Pages `security` (Password & sign-in), `backup` (Backup & sync, was `sync`), `troubleshooting` (Fix problems, split from the `backup` source tab) and `about` (About & updates, pinned under the list). Old ids kept as aliases: `sync`→`backup`, `admin`→`security`, `privacy`→`reading` (where Remote content is, until L3 makes it a page); `privacy` page special case in `page_hit` removed, "Privacy & security" dropped from Password & sign-in's earlier names (it is L3's label). Updater reload → `ABOUT`, write-failure reload → `TROUBLESHOOTING`, sign-in-again hand-over and masked-gap link → `SECURITY`. Page guard now `<= 22`. **Swap the ids `privacy`→`security` and `backup`→`about`, split out Troubleshooting** (Fix problems). Re-point the constants in `settings_view.rs` (715, 855: updater and cache rows). Update `account_page()`, remove the `privacy` special case, add the alias table (§6.2). | M | `settings.rs`, `catalog.rs`, `settings_page.rs` (tests at 2761–3340), `window/settings_view.rs`, `settings_wiring_tests.rs` |
| L3 | **Done 2026-12-09 (branch `settings/lane3-privacy`).** Page `privacy` (Privacy & security, after Password & sign-in) takes the `privacy` source tab: Remote content, Trusted senders, Read receipts (`requestReadReceiptDefault` joins `readReceiptResponse`) and Sender pictures; the `privacy`→Reading alias is gone. `deep_link` fixed entries point at it. **Privacy & security page**: move Remote content, Trusted senders, Read receipts (+ `requestReadReceiptDefault`) and Sender pictures off Reading and Composing. Fix the fixed `deep_link` entries. | S | `settings.rs` (privacy builder block ~1575–1604, `PAGES`, `COMPOSING`), `catalog.rs` (`deep_link`, `row_aliases`) |
| L4 | **Done 2026-12-09 (branch `settings/lane4-account`).** Account takes the `addresses` source part (Your addresses, then My other addresses, then Sub-addressing); Reply identity and the four signature switches are in Composing › Replying (`HOME` re-pointed); `UnsavedForm.page` = ACCOUNT; `addresses` and `identities` stay aliases of Account, "Addresses & signatures" and "Addresses" are earlier names; the composer, window and save hand-overs open ACCOUNT. The `account` load reads only the storage line and the `addresses` load the identities, so a failed identities read shows its error once (with Retry) and keeps the storage line. **Account absorbs Addresses**: identities, My other addresses and Sub-addressing go to Account › Email addresses. Reply identity and signature switches go to Composing › Replying. Set `UnsavedForm.page` = ACCOUNT. | M | `settings.rs` (`ADDRESSES`, `COMPOSING`, `HOME`, `source_rows_for` "addresses"), `server_settings.rs` (1547, tests 2588/2610), `app.rs` (`own_rows`), `settings_page.rs` (`OTHER_ADDRESSES_SECTION` ~1018, `login` gating ~1031, tests), `catalog.rs` (`extra`) |
| L5 ∥ L6 | **Done 2026-12-09 (branch `settings/lane5-rules`).** `filters` (Filters, alias `rules`, earlier names "Rules & auto-reply", "Filters & out of office", "Rules"), `vacation` (Out of office) and `recovery` (Recover deleted items, alias `recover`) are pages; `page::RULES` is gone. Each page loads only its own server part; Deleting & retention has none. `UnsavedForm.page` = VACATION for the out-of-office message and reply, FILTERS for the filter editor. A keyed `rules/server.vacation.*` link opens Out of office. The filter refresh and folder picker check FILTERS; the Restore/Load more status check now uses RECOVERY (it compared against `recover`, which was no page id). `account_page` lists filters, vacation, recovery. **L5: Filters and Out of office as two pages, Recover deleted items as its own page.** Rename the `rules` literals; set `UnsavedForm.page` = VACATION; route the `rules` alias. | M | `settings.rs` (`PAGES`), `window/settings_view.rs` (543–562, 892, 1908), `server_settings.rs` (1541–1544), `catalog.rs` (`extra`, `deep_link`), `settings_page.rs` tests |
| | **L6: Done 2026-12-09 (branch `settings/lane6-desktop`).** `desktop` (Desktop app, after General) is a page holding the `desktop` (Starting and closing) and `mailapp` (Mail links and files) sources; General keeps only its own source; the `desktop` alias is gone. The calendar-status refresh and the post-registration reload now check `DESKTOP`. Always shown on every platform (the platform-gated rows live inside it, and the start-at-login, tray and link rows are never all absent). Subtitle and Monitor icon added; earlier names "Default mail app", "Startup", "Link handling". Page guard now `<= 23`. Deviation: "General" is not in the page's earlier names (the lane-1 test forbids an earlier name equal to a current label). **L6: Desktop app page**: split `desktop` and `mailapp` off General. | S | `settings.rs` (`PAGES`), `window/settings_view.rs:574` (General keystore check), `catalog.rs` (aliases), wiring test ("start when you sign in" → `desktop`) |
| L7 | **Done 2026-12-09 (branch `settings/lane7-messagelist`).** `retention` is no longer a page: it is an alias of Message list (earlier names "Deleting & retention", "Deleting & archiving", "Retention"). The eight rows' `HOME` is now Message list, so six of them (including `retentionTrashDays`, `retentionJunkDays`) are native to the `message_list` schema tab and two (`confirmDelete`, `confirmArchive`) are borrowed from accessibility; sections are Display (named Message list until lane 8), Quick actions, Deleting & archiving, Loading & search (`emailsPerPage`, Search in, Clear search; the old Search section merged in). `page::RETENTION` stays as the alias constant. **Message list absorbs Deleting & retention**: deleting rows and retention days into Message list › Deleting & archiving; `emailsPerPage` into Loading & search. `retention` becomes an alias. | S | `settings.rs` (`MESSAGE_LIST`, `RETENTION`, `HOME`), `settings_view.rs:1883` test, wiring test |
| L8 | **Done 2026-12-09 (branch `settings/lane8-reading`).** Reading is now Opening messages, Message display (now with `spam.showClean`, "Show spam score on clean mail too"), Attachments and Downloads (the five filename/export rows, `HOME` = reading, borrowed from the files tab). The `spam` source is gone (`spam` stays an alias of Reading); Files keeps Display, Icons and Behaviour. Message list's first section is now "Display". **Reading › Downloads**: move "Messages saved as files" from Files. Spam score goes under Message display. | S | `settings.rs` (files/reading builders, `READING`) |
| L9 | **Done 2026-12-09 (branch `settings/lane9-notifications`).** Sections are now Do not disturb, New mail (with the taskbar unread badge rows), Calendar notifications, Sound (Tone), On this computer (system notifications, message preview); "In-app notices" moved to Accessibility in L10. Tone no longer depends on the system-notifications switch (it is a synced tone for the new-mail and calendar sounds, not a per-device alert); the preview row keeps that dependency and sits right under the switch. **Notifications regroup** in Bulwark's order (Do not disturb first, unread badge in New mail, On this computer). Settle the Tone dependency (§6.8). | S | `settings.rs` (`NOTIFICATIONS`), `catalog.rs` (`dependency`) |
| L10 | **Done 2026-12-09 (branch `settings/lane10-a11y`).** Text size, Message text size, Show messages as, Plain text mail font, Actions button, Unread counts, Notification duration and Confirm before sending/deleting/archiving are on Accessibility in its schema order (`HOME` keeps only `plainTextFont` → accessibility, since the Reading schema tab also has it); Appearance is Light or dark, Colour, Text & motion, Layout, Sidebar, Shape; Notifications lost In-app notices, Message list lost the two Quick actions rows and the two confirms. `a11y::reset_keys()` is exactly the page's keyed rows (test compares both ways); Do not disturb stays with Notifications. Row aliases for the old words ("Text & layout", "In-app notices", "Theme"...). **Accessibility homes (owner decided 2026-12-09: follow Bulwark)**: move the 10 rows listed in §3, and put Appearance's headings in Bulwark's names. Update `a11y::reset_keys()` to the page's new rows; the "Reset puts back only this page" rule is from 0.7.0. | M | `settings.rs` (`HOME`, `APPEARANCE`, `MESSAGE_LIST`, `READING`, `COMPOSING`, `NOTIFICATIONS`), `src/a11y.rs`, wiring tests (`every_setting_has_one_page` key list) |
| L11 | **Done 2026-12-09 (branch `settings/lane11-capabilities`).** `settings_page::Caps` is read from the account's JMAP session when Settings opens (the account Settings shows); a page it lacks leaves the list: Filters without `jmap:sieve`, Out of office without `jmap:vacationresponse` and Sieve, Calendar without `jmap:calendars`, Contacts without `jmap:contacts`, Files without `jmap:filenode`, Recover deleted items without `urn:stalwart:jmap` on a password session or once the archive answers that it needs an Enterprise licence (`server_settings::UNLICENSED`, kept per account). A browser sign-in keeps Recover (its page offers Sign in again); Password & sign-in is never hidden. Unknown capabilities (the demo, no session) keep every page; a page that becomes hidden while open stays listed until left, so nothing flashes away and back. A search hit or a link opens a hidden page with "Not available on this server" and the reason first, and its server parts are not read. **Capability gating**: hide the nav rows of `filters`, `vacation`, `calendar`, `contacts` and `files` when the session lacks the capability. `recovery` is hidden only when the server lacks it or has no valid licence; when an OAuth session is the cause, keep it visible with a "Sign in again" button. Do not hide `security` (Password & sign-in): it is the only home of the Stalwart admin key (Z63, F65), and a missing capability there usually means signing in again would fix it, so show the page with the reason and a "Sign in again" button (owner, 2026-12-09). A search hit on a hidden page opens it with its "Not available on this server" note. The offline demo keeps every page. | M | `settings_page.rs` (`shown_tabs`, `Page::new`, `search`), `window/settings_view.rs` (session capabilities), `server_settings.rs` (`offline_note`), `the_pages_are_few_and_none_is_empty` |
| L12 | **Done 2026-12-09 (branch `settings/lane12-search`).** `catalog.rs` ports Bulwark's `searchWords`/`matchesAllWords`/`matchesSubResult` (`lib/settings-search.ts:610-657`): every query word must start a word (CJK/Thai by substring), all in one row (name + choices/button text, description, aliases); a single word under 6 letters ignores the description. `page_hit` matches label, id, aliases and earlier names as one text (`settings-app.tsx:846`); `sections` treats heading + terms as one row; section headings in `matching_rows` and `page_matches` use the same rule. Bulwark's en synonyms (`uxs_structure.search`, `uxp2_settings.search`) added to `row_aliases` or `extra` terms where mdmail has the row. **Search matcher**: Bulwark's word-prefix, all-words-in-one-row rule; Bulwark synonyms as `row_aliases`. | M | `catalog.rs` (`row_hit`, `page_hit`, `page_has_rows`, `sections`), `settings_page.rs` search tests (~3230, 3622), wiring test |
| L13 | **Done 2026-12-09 (branch `settings/lane13-admin`).** Sidebar in `admin::GROUPS` (Dashboard; Server: Accounts, Domains, Delivery queue, DMARC reports, Cluster; Operations: Tasks, Actions; System: Monitoring, Logs) with plain headings (the Dashboard/Management expanders are gone); Overview keeps Bulwark's label "Overview" (sidebar id `dashboard`), the ten metric pages are Monitoring with chips under the header (it opens on the last one shown, or the one a search names). Search box over pages (settings matcher, `admin::page_info` keywords). Header has a description line; Tasks/Cluster sub-pages moved from the title row to the chips row. Old ids (`overview`, `network`…) still parse. A refused key (401/403) shows an "Admin key" button that opens Password & sign-in. **Admin shell alignment** (§3.1): grouped sidebar with headings, Monitoring split from Dashboard, admin search box, page header line. The key stays in Password & sign-in; the Admin empty state links there. | M | `src/admin.rs` (`SECTIONS` → groups + keywords), `src/dashboard.rs` (`TABS`), `src/ui/admin_page.rs`, `src/ui/window/admin_view.rs` |
| L14 | **Done 2026-12-09 (branch `settings/lane14-cleanup`).** The eleven keyless Accessibility "info" rows are removed from `ui/settings-schema.json` (they were already skipped by `schema_rows_in`); `tidy()` re-checked after all moves, test `no_page_has_an_empty_heading_and_accessibility_has_no_pointer_rows` added; CHANGELOG entry written. Not regenerated: the hand-drawn `docs/mockups/settings-*.html` and probes (no Settings dump files are stored in the repo; the demo `settings rows` dump needs a running window). **Clean-up**: drop the Accessibility info rows; re-check the `tidy()` empty-heading rule after all moves; regenerate the mockup and automation Settings dumps; CHANGELOG entry ("Existing page links and names still resolve" plus the earlier-names list). | S | `settings.rs` (`schema_rows_in` "info" handling), `docs/mockups/*`, `CHANGELOG.md` |
| L15 | **Scrapped by the owner (2026-12-09).** No SectionNav jump chips under page titles. Do not propose again. | — | `settings_page.rs` (`draw_page`), maybe `markdown-shared-rs` `settings::Form` |

Ordering:

- L1 and L2 come first: they change ids and touch every test.
- L3–L9 are row moves that each touch a few files, with low risk.
- L10 (Accessibility) is decided: the owner chose on 2026-12-09 (PLAN.md) to follow Bulwark, so it no longer waits.
- L11 and L12 change behaviour and are reviewed on their own.
- L13 is independent of the rest; it can run in parallel any time after L1.

After each lane, run `cargo test` for `settings_wiring_tests`, `settings_page` and `catalog`. Then do a manual pass in the background demo (`docs/mockups`): every page opens, every old id opens its new page, and search finds "app passwords", "out of office", "tray", "trash retention", "remote content" and "stalwart admin".
