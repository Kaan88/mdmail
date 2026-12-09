# mdmail vs Bulwark 1.22.2: everything except mail (single-user view, plus Admin)

Sources: mdmail main @ c1cea351, Bulwark webmail @ 489a6eb (1.22.2), Stalwart upstream v1.2.4
(`efe45e2`, 2026-12-07; cited as `stalwart/...@v1.2.4`).

The first version of this audit read a Stalwart fork checkout from 2026-11-10 (before v1.1.1) and
assumed a Community server. Every Stalwart claim below was re-checked against v1.2.4 on 2026-12-09.
The owner's server runs Stalwart Enterprise, current release, so Enterprise-only objects are
available to them. Community behaviour is noted only as a fallback (no licence, or an expired one).

## 1. "Masked passwords are missing": masked addresses

### What it most likely means
Masked **addresses** (Bulwark "Masked addresses", Settings > Account security; components/settings/masked-addresses-section.tsx, shown at account-security-settings.tsx:1547). Nothing else fits:
- Bulwark has no "masked password" feature. The only password-hiding UI is the eye toggle on the "Link the mobile app" re-auth field (account-security-settings.tsx:951, :1293-1307; locales/en/common.json:2742-2772), which pairs Bulwark's own phone app. Not relevant to mdmail.
- App passwords are present in mdmail (catalog.rs:38, security.rs) and show whenever account security shows, so the owner would not call them missing unless the whole security page is missing (see cause 1).

### What Stalwart v1.2.4 does (corrected)
- **No Enterprise gate.** v1.1.1 (2026-11-16) moved masked addresses to the open-source edition (`stalwart/CHANGELOG.md:395@v1.2.4`). `assert_enterprise_object` now gates only `ArchivedItem`, `Metric` and `Trace` (`stalwart/crates/jmap/src/registry/mod.rs:24-41@v1.2.4`). The first audit's claim that MaskedEmail is gated in every 1.x release was wrong. On v1.2.4 no answer carries the "only available in the Enterprise edition" text for MaskedEmail.
- **When the session lists `urn:stalwart:jmap`.** No permission is needed: `account_capabilities` returns `true` for `Capability::Stalwart` (`stalwart/crates/jmap/src/api/session.rs:223-226@v1.2.4`). Two filters still apply:
  - The account must be the signed-in user's own (`is_owner`, `session.rs:65-82@v1.2.4`). Shared accounts never get it.
  - An OAuth token must hold a scope that intersects `OAuthScopes::STALWART` = security | settings | full (`session.rs:236, :263@v1.2.4`; `stalwart/crates/common/src/auth/oauth/scope.rs:65@v1.2.4`; `allows_oauth_scopes` uses `intersects`, `stalwart/crates/common/src/auth/access_token.rs:566-569@v1.2.4`). The top-level session capability is dropped the same way (`session.rs:122-128@v1.2.4`).
  - Password and app-password sign-ins are not scope-restricted, so they always get it on the user's own account. An app password's or API key's permission list (`Inherit`/`Disable`/`Replace`) does not change the capability (`access_token.rs:131-157@v1.2.4`). It only changes which methods succeed.
  - A token with the `full` scope is unrestricted (`scope.rs:551-560@v1.2.4`). mdmail never asks for `full` (src/oauth.rs:15-17).
- **What `x:MaskedEmail/query` needs.** It needs the permission `sysMaskedEmailQuery`, and `/get` needs `sysMaskedEmailGet` (`object_type.query_permission()` and `get_permission()`, `stalwart/crates/jmap/src/api/auth.rs:106-110, 310-315@v1.2.4`). Without it the answer is `forbidden`, "You are not authorized to perform this action" (`auth.rs:329-331@v1.2.4`).
  - Default user, group and admin roles include `sysMaskedEmail*` (`stalwart/crates/common/src/auth/permissions.rs:337-349@v1.2.4`).
  - Under OAuth they are allowed only by the `settings` scope (or `full`) (`scope.rs:504-519@v1.2.4`). The `security` scope alone shows the capability but refuses MaskedEmail.
  - Methods are `x:MaskedEmail/*`, accepted without listing `urn:stalwart:jmap` in `using` (`stalwart/crates/jmap-proto/src/request/method.rs:258, :380@v1.2.4`; `stalwart/crates/jmap/src/api/request.rs:120@v1.2.4`).
  - mdmail's capability list, method names and `enable` property match the schema (`MaskedEmail { enable, accountId, email, description, forDomain, createdAt, createdBy, expiresAt, url }`, `stalwart/crates/registry/src/schema/structs.rs:4454-4468@v1.2.4`; src/masked.rs:13, :52-56).
- **`STALWART_UPDATE_ROLE_PERMISSIONS` does not apply.** That start-up switch (ROADMAP S5; introduced in v1.0.3 and repeated in the v1.1.0, v1.2.0 and v1.2.4 upgrade notes, `stalwart/CHANGELOG.md:489, :437, :269, :12@v1.2.4`) adds only permissions numbered after v1.0.0's last one, `SysWebHookQuery` = 642 (`stalwart/crates/common/src/manager/defaults.rs:580, :621-630@v1.2.4`). `sysMaskedEmail*` are 397-401 (`stalwart/crates/registry/src/schema/enums.rs:2601-2605@v1.2.4`), so the switch never adds them. Default roles created by v1.0.0 or later carry them (the 2026-11-10 fork had them in the user defaults too). A role that lacks them has to be fixed by hand, but mdmail would then show "Not allowed", not hide the section (see below). It matters for `sysMailRule*` (675-679), `sysBlockedSender*`, `sysSafeSender*` and `sysCalendarSettings*`.
- **How mdmail reacts** (src/server_settings.rs:527-553, :864-870):
  - No capability on the account: the section is hidden (`masked_state=3`, `masked_shown=false`).
  - The answer is `unknownMethod`, `unknownCapability`, `notImplemented`, `unsupported`, or `forbidden` with the Enterprise text (src/masked.rs:44-47): hidden.
  - Any other `forbidden`, such as a missing permission or a token with `security` but not `settings`: **shown**, with "Not allowed" (state 2, server_settings.rs:256).
  - Any other failure: shown, with "Could not load" (state 4).
  - So on v1.2.4 a missing role permission does not hide the section.

### Cause (ranked, for the owner's Enterprise server on v1.2.4)
1. **The session has no `urn:stalwart:jmap` for the account, because the browser (OAuth) sign-in holds none of the security, settings or full scopes.** `masked::context` is then None and the section is hidden (server_settings.rs:531-534). Account security is hidden too, because `security::rows` returns None. That also fits "passwords" going missing.
   - v1.2.4 always lists `urn:stalwart:oauth:scope:security`, `:settings` and `:full` in `scopes_supported` (`stalwart/crates/common/src/auth/oauth/mod.rs:36-56@v1.2.4`). mdmail asks for the first two (src/oauth.rs:17, :71-80), so a fresh sign-in normally gets them.
   - Ways a session ends up without them:
     - The session was saved before mdmail asked for the scopes.
     - The sign-in fell back to "sign in without them" after an `invalid_scope` (`REDUCED_NOTE`, src/oauth.rs:181, :202-206). For example, a fixed (non-registered) client was used whose allowed scopes leave them out; the grant is the intersection with the client's allowed scopes (`stalwart/crates/common/src/auth/oauth/client.rs:426-443@v1.2.4`).
     - The sign-in went through an external OIDC provider, whose `scopes_supported` has no `urn:stalwart:*`, so mdmail's `pick_scope` drops them.
2. **The server is not actually running v1.1.1 or later code** (for example a build of the 2026-11-10 fork), **and its licence is not active** (missing or expired: `is_enterprise_edition` needs a non-expired licence, `stalwart/crates/common/src/enterprise/mod.rs:251-255@v1.2.4`). Such a server still answers `forbidden` with the Enterprise text, and mdmail hides the section. Account security would then still show, which tells this cause apart from cause 1. Unlikely if the owner's "Enterprise and current" is right, but cheap to rule out.
3. **mdmail is pointed at an account that is not the user's own** (a shared or other account as `c.account`). `is_owner` then removes the capability. Unlikely for a personal setup.
4. **Demo mode**: `rows("security")` in the demo returns `offline_rows`, which lists Two-step, App passwords, API keys and Encryption at rest but no Masked addresses (server_settings.rs:827-838, :848). If the owner looked in the demo, the section is simply absent.

Not a cause on v1.2.4: a role without `sysMaskedEmail*`, an app password whose permissions leave them out, or an OAuth token with `security` but not `settings`. All three answer `forbidden` without the Enterprise text, and mdmail then shows the section with "Not allowed".

Inconsistencies that make it look broken rather than unavailable:
- Settings search indexes "Masked addresses" and "Create masked address" under Security (src/ui/settings_page/catalog.rs:42-43), so search finds a section the page then never draws.
- The composer From menu always shows a "Masked addresses" heading and "New masked address…" on any live session (src/ui/window/composing.rs:1582-1589) even when the server cannot make one; choosing it then says "This server does not offer masked addresses." (composing.rs:676). The settings page hides; the composer advertises.
- Bulwark-only gap on any edition: Bulwark 1.22.0 (CHANGELOG.md:242, #1703) lets you pick the masked address domain (`emailDomain`, masked-addresses-section.tsx:21-31, :117-119, :245-248, notice `domain_not_allowed` common.json:2588). mdmail's create sends only description and forDomain (src/masked.rs:134-139) and has no domainNotAllowed notice. v1.2.4 accepts `emailDomain` and answers a domain the account does not own with a `forbidden` SetError, "The specified domain is not valid for this account." (`stalwart/crates/jmap/src/registry/mapping/masked_email.rs:68-90@v1.2.4`). Without it, the server uses the account name's domain (`:99-110`).

### How to confirm on the owner's server (read-only)
With the same credential mdmail uses (the stored OAuth token, or the password or app password):
1. `GET /.well-known/jmap`. Look under `accounts.<primary mail account>.accountCapabilities` for `urn:stalwart:jmap`. If it is missing and the sign-in is OAuth, it is cause 1. If it is missing with a password or app-password sign-in on the user's own account, the server is not v1.2.4 behaving as above.
2. `POST` to the session's `apiUrl` with `{"using":["urn:ietf:params:jmap:core","urn:stalwart:jmap"],"methodCalls":[["x:MaskedEmail/query",{"accountId":"<id>"},"0"]]}`. Read the answer:
   - a list: the server is fine, and mdmail's hiding is the bug;
   - `forbidden` with "only available in the Enterprise edition": cause 2;
   - `forbidden` with "You are not authorized to perform this action": a role, app-password or scope permission is missing (mdmail should then show "Not allowed", not hide);
   - `unknownMethod`: not a Stalwart registry.
3. For cause 2, with the admin API key: `x:Enterprise/get` (the licence settings, `stalwart/crates/registry/src/schema/structs.rs:3458@v1.2.4`). Then check the running version in the WebUI or the start-up log.
mdmail's own hint for cause 1 is `oauth::lacks_requested_scope` (src/oauth.rs:148), and in the UI the Password & sign-in page has no account-security rows either.

### Fix
- S: when `load_masked` gets the Enterprise answer (only from servers older than v1.1.1 without an active licence), keep the section and show one line: "This server needs Stalwart 1.1.1 or later, or an Enterprise licence, for masked addresses." Tell it apart from plain unsupported (split `MErr::enterprise_only()` out of `unavailable()`). Keep hiding for unknownMethod and unknownCapability. (A deliberate divergence from Bulwark, which hides. A desktop user cannot see the server admin console.)
- S: gate the composer From "Masked addresses" heading/"New masked address…" on the same state (hide or disable with the same reason) instead of `Session::Live`.
- S: drop catalog.rs:42-43 hits, or route them to the explanation row, when the section is hidden.
- S (the likely fix for the owner, cause 1): if the session lacks `urn:stalwart:jmap` and the sign-in is OAuth without the security and settings scopes, show "Sign in again to manage password and security settings" (needs `scopes_requested` from login_store.rs:264). Do the same when the token has `security` but not `settings`: masked addresses then answer "Not allowed".
- S/M: add the masked-domain picker (`emailDomain`, choices from identities' domains) and the `domainNotAllowed` notice to match 1.22.x.
- Server side: nothing is needed on v1.1.1 or later, on any edition. (The first audit's "needs an Enterprise licence" was wrong.)

## 2. Feature table (everything except mail and admin)
Status: present = reachable from mdmail's UI; partial; missing; wrong (does something incorrect). Value = for one person on their own Stalwart. B = Bulwark, M = mdmail.

### 2a. Calendar, contacts, files
| area | Bulwark feature (file) | mdmail status + evidence | 1-user value | size |
|---|---|---|---|---|
| calendar | Views Day/Week/Month/Agenda/Tasks (B stores: `CalendarViewMode = 'month'\|'week'\|'day'\|'agenda'\|'tasks'`; no Year view in B either) | present: src/ui/calendar_page.rs:57 `enum View`, view menu :307 | high | - |
| calendar | Calendar opens in / view remembered | present: src/settings.rs:491, calendar_page.rs:581 (S-keyless-049) | med | - |
| calendar | Create event: double-click slot, right-click "New event / New all-day event" (empty-space-context-menu.tsx) | present: calendar_page.rs:1466-1467, :3104-3107 | high | - |
| calendar | Click lower half of hour starts at :30 (CL 1.22.1, #1874) | missing: slot hits are whole hours, calendar_page.rs:2497; `new_at` :1475 | med | S |
| calendar | Default event length setting (CL 1.22.0; B components/settings/calendar-settings.tsx:48 `defaultEventLength`) | missing: new event fixed 1 h, calendar_page.rs:1476-1477; no key in ui/settings-schema.json | med | S |
| calendar | Quick-create popover (title-only at click) (quick-create-popover.tsx, quick-event-input.tsx) | missing: `cal_editor::quick_event`/`quick_label` (src/cal_editor.rs:1125,1132) have no caller; double-click opens full editor | low | S |
| calendar | Drag to move, drag edge to resize (week/day views) | present: Act::Move/Resize calendar_page.rs:155-157, drag :289, window/calendar_view.rs:776 | high | - |
| calendar | Recurrence editor incl. custom rule (recurrence-editor.tsx) | present: calendar_editor.rs:92-95 (Repeat, custom dialog CN/CUnit/CDay/CEnds) | high | - |
| calendar | This / this-and-following / all scope for edit, move, resize, delete (recurrence-scope-dialog.tsx) | present: calendar_page.rs:117, :235-247, :1618-1627 (series split + following refusal :1608) | high | - |
| calendar | Reminders on events, calendar defaults (alert-list-editor.tsx) | present: calendar_editor.rs:92 Reminder/AddReminder, `use_default` :233 | high | - |
| calendar | Reminder notifications, snooze, missed reminders (missed-reminders-dialog.tsx, use-calendar-alerts.ts) | present: src/ui/window/system.rs:375 (snooze from toast), :673-696 (missed); cross-login :561/:600 | high | - |
| calendar | Per-calendar default alerts (timed / all-day) in calendar management (B calendar-management-settings.tsx:200-220) | missing: Settings > Calendar rows have no alert controls, src/server_settings.rs:912-935 | med | S |
| calendar | All-day events, all-day strip | present: calendar_editor.rs:92 AllDay; calendar_page.rs:227 AllDayToggle/AllDayMore | high | - |
| calendar | Time zone of an event (picker, "your time") (event-modal.tsx:1701) | partial (picker cut): calendar_editor.rs:12 says picker cut; other-zone events keep zone and show "Your time" :1234; setting `timeZone` cut (docs/FEATURE-CUT.md:32) | low | S |
| calendar | Show as Busy/Free (event-modal.tsx:1816); all-day starts free (CL 1.21.3 #1684) | present: calendar_editor.rs:93 FreeBusy, :1303 | med | - |
| calendar | Visibility Public/Private/Secret (CL 1.21.3 #1712; event-modal.tsx:1829) | missing UI: `privacy` read and kept (calendar_editor.rs:236,361) but no EHit control (:91-95) | low (only matters when shared) | S |
| calendar | Event status confirmed/tentative/cancelled (CL 1.22.1 #1909; event-modal.tsx:1854) | missing: no editor control; status only displayed/exported (src/calendar.rs:1180, :1297) | med | S |
| calendar | Per-event colour (CL 1.21.3 #1668; event-modal.tsx:1871) | partial: right-click Colour menu only, calendar_page.rs:202-203, window/calendar_view.rs:804; not in editor | low | S |
| calendar | Overlap warning in editor (CL 1.21.3 #1685; event-modal.tsx:874) | missing: only layout overlap `calendar::overlap_layout` src/calendar.rs:705 | med | S |
| calendar | Meeting link / virtual location field (event-modal.tsx:1909) | missing: `virtualLocations` kept on save only (cal_editor.rs:336) | med | S |
| calendar | Event attachments: show, add, remove (CL 1.22.0 #1597; event-modal.tsx:2101) | missing: no "attach" anywhere in calendar_page/editor/cal_editor | med | M |
| calendar | Expandable large editor dialog (CL 1.21.3 #1757) | missing (editor is fixed panel) | low | S |
| calendar | Location on month/week/day tiles (CL 1.21.3 #1686) | present: `Occ.location` calendar_page.rs:3905 drawn in tiles | low | - |
| calendar | Event hover preview / details popover (event-detail-popover.tsx) | present: S-calendarHoverPreview; details panel calendar_page.rs:3030 | med | - |
| calendar | Duplicate event; Copy to calendar from read-only/subscribed (CL 1.21.3 #1513; copy-to-calendar-dialog.tsx) | present: Duplicate offered for any event calendar_page.rs:3131, window/calendar_view.rs:794 (editor picks a writable calendar) | med | - |
| calendar | Move event to another calendar | present: CtxAct::MoveMenu/MoveTo calendar_page.rs:200-201, window/calendar_view.rs:795 | med | - |
| calendar | Export event as .ics (event-context-menu.tsx:189 `events.export_ics`) | missing (backend only): `calendar::event_ics` src/calendar.rs:1154 has no caller; GAPS.md "Backend with no screen yet" | med | S |
| calendar | Copy title / copy link (event-context-menu.tsx) | missing | low | S |
| calendar | Calendar search (calendar-search.tsx, toolbar :320) | present: search field filters calendar (window/calendar_view.rs:245, window.rs:3504) + global search over CalendarEvent/query (src/gsearch.rs:572, open_global_event calendar_view.rs:326) | med | - |
| calendar | Import .ics file with reminder choice (ical-import-modal.tsx) | present: Act::ImportPick/ImportRun calendar_page.rs:178-181; src/ui/cal_dialogs.rs:79 | high | - |
| calendar | Import .ics from URL once | present: calendar_page.rs:179, window/calendar_view.rs:706 | med | - |
| calendar | Subscribe to ICS URL, refresh interval, edit, refresh now, unsubscribe (ical-subscription-modal.tsx) | present: calendar_page.rs:184-188, sidebar menu :3109-3112, window/calendar_view.rs:716; feed guard src/feed_guard.rs | high | - |
| calendar | Local-network ICS allowlist (CL 1.22.1 #1912, ICAL_ALLOWED_LOCAL_ORIGINS) | wrong for home-lab user: local/LAN feeds are always refused (src/feed_guard.rs, G-006) with no allow list | med (home-network CalDAV/ICS servers) | S |
| calendar | Own calendars: create / rename / colour / show-hide / set default / delete (create-calendar-modal.tsx, calendar-management-settings.tsx) | present in Settings > Calendar: src/server_settings.rs:912-935, page def src/settings.rs:723; visibility also by sidebar checkbox window/calendar_view.rs:734 | high | - |
| calendar | Same management from the calendar sidebar (right-click own calendar; calendar-sidebar-panel.tsx) | missing: sidebar menu only for Subscribed calendars, calendar_page.rs:3109 (`None => return Act::None`) | med | S |
| calendar | Calendar reorder | present (backend + sidebar?): src/ctxmenu.rs:364 sortOrder move; not re-verified in UI | low | - |
| calendar | Birthday calendar from contacts | present: src/cal_extra.rs:63,120; setting S-showBirthdayCalendar | med | - |
| calendar | Week numbers, working days, limited hours, hide non-working days, free scroll, tinted events, month timed events | present: parity S-calendar* rows; calendar_page.rs:520 | med | - |
| calendar | Narrow week all-day (B `calendarNarrowWeekAllDays`) | partial: key read with no Settings row (GAPS.md "Settings keys read with no row") | low | S |
| calendar | Answer invitations you receive (Accept/Maybe/Decline, RSVP note) in calendar and reader (rsvp-buttons.tsx; pending-invitations.tsx CL 1.22.0) | archived D (flag): buttons drawn calendar_page.rs:3040-3071 but `rsvp: None` window/calendar_view.rs:685 and `Act::Rsvp(..) => {}` :793 | HIGH: a single user still receives invites from others | M |
| calendar | Create event from a message (CL 1.22.0 #1579) | missing: no "Create event" in reader/ctxmenu (grep src) | med | S |
| calendar | Inviting guests / availability / find-a-time / forward invitation / free-busy share (scheduling-assistant.tsx, find-a-time.tsx, free-busy-share-button.tsx) | cut/archived D, G-009 | low | - |
| calendar | Print calendar (calendar-print.tsx) | archived O | low | - |
| tasks | Task list view, lists in sidebar, new task, quick add with due ("tomorrow") | present: View::Tasks calendar_page.rs:57, TaskList :215, quick_task src/cal_extra.rs:368, window/calendar_view.rs:786 | med | - |
| tasks | Task fields: title, done, due+time, priority, list, repeat, notes (task-modal.tsx) | present: src/ui/task_panel.rs:1-5 | med | - |
| tasks | Task alert/reminder (task-modal.tsx:566; CL 1.21.3 #1828 counts from due) | missing UI: `alert` only carried through (task_panel.rs:81,172) | med | S |
| tasks | Task progress (needs-action/in-process/completed/cancelled) (task-modal.tsx:529) | partial: only done/not done (task_panel.rs:172) | low | S |
| tasks | Subtasks as child tasks, "Add subtask" (CL 1.22.0 #1048; task-modal.tsx:403) | partial: "Steps" checklist instead (task_panel.rs:72, cal_extra.rs:396-402); no parent/child tasks | low | M |
| tasks | Custom repeat rule for tasks (CL 1.21.3 #1647) | partial: Never/Daily/Weekly/Monthly/Yearly only (task_panel.rs strings) | low | S |
| tasks | Tasks as their own app (CL 1.21.3) | wont-do (S-showTasksApp) | low | - |
| contacts | List, search, group by letter, sort by last name, favourites | present: src/ui/contacts_page.rs:63 Search, :81 Favourite; src/contacts.rs:331-332 | high | - |
| contacts | Create / edit / delete contact | present: contacts_page.rs:79 EditContact/DeleteContact; window/contacts_view.rs:362 | high | - |
| contacts | Editor fields: prefix, given, surname, org, job, typed email/phone/address/dates/website, notes, photo, address book (contact-form.tsx) | present: src/ui/contacts_page/editor.rs:1-4, :33-39, Slot :43 | high | - |
| contacts | Nickname, middle name, suffix, department, online services/IM, personal info, gender, anniversaries kinds (contact-form.tsx:1010, :1376) | partial: preserved on save (contacts_x.rs build_card keeps unknown) and partly displayed, but no editor rows (editor.rs:33-43; no nickname/middle/suffix/department/im) | med | M |
| contacts | Custom phone/email label typed by user (CL 1.21.3 #1807; contact-form.tsx:1148) | partial: existing label kept and selectable, cannot type a new one (src/contacts_x.rs:45-59) | low | S |
| contacts | Organisation name suggestions (CL 1.21.3 #1697) | missing (no suggest in editor.rs) | low | S |
| contacts | Organisation-type contact (kind=org) (contact-form `type_organization`) | partial: shown as chip (contacts_x.rs:692), not creatable | low | S |
| contacts | Photos: add/change/remove, shrink | present: window/contacts_view.rs:555 pick photo, editor.rs; G-012 | med | - |
| contacts | Categories: assign in form (contact-form.tsx:1323), filter, rename/delete (contacts-sidebar.tsx:688) | partial: sidebar filter only (src/contacts.rs:467-471, contacts_page.rs:367); no way to assign; rename/delete fns src/contacts.rs:683,710,717 have no caller; Settings > Contacts "Categories" section (ui/settings-schema.json:1853) is an empty header | med | S |
| contacts | Address books: create/rename/default/delete (address-book manage) | present: Settings > Contacts src/server_settings.rs:937-950, settings.rs:724 | med | - |
| contacts | Move contact to another address book (contact-list.tsx:634) | present via editor book picker contacts_page.rs:600,835 | low | - |
| contacts | Multi-select + bulk delete/export/move (contact-list.tsx:655) | missing: single selection only (contacts_page.rs:191) | med | M |
| contacts | List filters: has email/phone/photo, birthday month, org, location, domain (contact-list.tsx:571) | missing | low | M |
| contacts | vCard import (with skip of known), export all/shown/one | present: contacts_page.rs:78, window/contacts_view.rs:494-553; Settings buttons src/settings.rs:1320-1321; file drop window/file_drop.rs:188 | high | - |
| contacts | Duplicates view and merge (contact-duplicates-view.tsx, contact-merge-dialog.tsx) | present: contacts_page.rs:66 DupMerge/DupMergeAll, window/contacts_view.rs:456-465 | med | - |
| contacts | Write email to contact, copy line | present: contacts_page.rs:64 Email/CopyLine/WriteLine | high | - |
| contacts | Hide blank iOS categories (CL 1.21.3 #1826) | not verified | low | S |
| contacts | Contact groups (list, detail, "groups on contact page" CL 1.22.1) | archived F | low-med | - |
| contacts | Directory, activity, print | cut/archived R, Q, O | low | - |
| files | Browse folders, breadcrumbs, folder tree, Recent, Starred, Trash | present: src/ui/files_page.rs:150-152 Crumb/Nav, Tool::Star/Trash/Restore :53 | high | - |
| files | Upload files, upload folder, drop from OS, conflict dialog | present: files_page.rs:53 Upload; palette src/palette.rs:145 (Upload folder: palette only); window/files_view.rs:530,620 | high | - |
| files | Download, Download ZIP | present: files_page.rs:53; window/files_view.rs:691 | high | - |
| files | "Download to a folder" without ZIP (CL 1.22.0 #1810; file-browser.tsx:1014) | missing | med | S |
| files | New folder, new text file, rename, move (folder picker), delete/trash, empty trash | present: files_page.rs:53 Tool enum | high | - |
| files | Copy/cut/paste and Duplicate (file-browser.tsx:1023,1087) | missing (backend only): `files::paste`/`duplicate` src/files.rs:863-921 have no caller (GAPS.md) | med | S |
| files | Undo of move/trash/rename (files-app.tsx:508) | present: window/files_view.rs:44,77 Undo status button | med | - |
| files | Drag files to folders in-app | present: files_page.rs:189 drag | med | - |
| files | Preview (images, text, PDF, eml, HTML), details panel | present: window/files_preview.rs:219,312,325; G-014 | high | - |
| files | Print from preview (CL 1.21.3) | archived O | low | - |
| files | Grid/list, sort, thumbnails, icons, hidden files settings | present: parity S-keyless-054..060 | med | - |
| files | Search in Files | present: files_page.rs:219-220 query; global search gsearch.rs Scope::Files | med | - |
| files | Quota display | present: files_page.rs:204-205 quota line | med | - |
| files | Attach from Files / save attachment to Files | present: files_page.rs:53 Tool::Attach; window/files_view.rs:918 Blob/copy | high | - |
| files | Import .eml from Files into mail (import-eml-dialog.tsx) | missing (eml only previewed: window/files_preview.rs:312) | low | S |
| files-sync | Desktop folder sync / WebDAV / WOPI office editing (desktop-files-settings.tsx, wopi-editor.tsx) | cut G-083 | med (sync is the one thing a desktop app could beat the web at) | L |
| sharing | Share calendars/address books/files; "What you share" (CL 1.22.0) | archived B/C, cut G-043 | low | - |

### 2b. Account & security, identities, rules, vacation, quota, notifications, import/export, appearance, shortcuts, accessibility, i18n, login
Capability gating notes:
- **Security page (M `src/security.rs:487` `rows()` returns `None` when `st.cap` is None).** `st.cap` comes from `management_capability()` (`security.rs:22`), which reads the *account's* `urn:stalwart:jmap` capability. S always advertises `Capability::Stalwart` on the user's own account, with no permission check (`stalwart/crates/jmap/src/api/session.rs:223-226@v1.2.4`; shared accounts never get it, `:65-82`). It then filters it by OAuth scope (`session.rs:236, :263@v1.2.4` maps it to `OAuthScopes::STALWART` = security | settings | full, `stalwart/crates/common/src/auth/oauth/scope.rs:65@v1.2.4`).
  - Password or app-password sign-in: always shown.
  - OAuth sign-in: shown only if the token holds a Stalwart scope. M asks for `urn:stalwart:oauth:scope:security` and `urn:stalwart:oauth:scope:settings` (`oauth.rs:17`). If neither is granted, the whole Security part goes and `explain()` (`security.rs:163`) says to sign in again. If only `security` is granted, the capability is there, but masked addresses, public keys, account settings and encryption at rest are refused: they need `settings` (`scope.rs:504-519@v1.2.4`).
  - When nothing is left, `app.rs:692` with `settings.rs:902` (`security_or_note`) shows a note. No silent blank.
- **Password change and two-step sign-in are hidden for OAuth sessions** (`security.rs:491` `if st.password_session`). This matches B's `withoutPassword` (`account-security-settings.tsx:1505`). S still supports a password change over OAuth with the security scope (`sysAccountPassword*`, `scope.rs:483-484@v1.2.4`), so for an OAuth-only user this is a real gap on both sides.
- **API keys** are shown only when the auth info says `api_keys_available` (`security.rs:518`). **Encryption at rest and public keys**: any error in the crypto load sets `crypto_available=false` and hides the section silently, with no message (`security.rs:956-963`).
- **Enterprise gate (v1.2.4).** S gates only `ArchivedItem`, `Metric` and `Trace` (`stalwart/crates/jmap/src/registry/mod.rs:24-41@v1.2.4`). MaskedEmail left that list in v1.1.1. The owner's server is Enterprise, so all of them are available. Without a valid licence (Community, or an expired licence), those three answer `forbidden`, "only available in the Enterprise edition".
  - User-default permissions (`stalwart/crates/common/src/auth/permissions.rs:337-357@v1.2.4`):
    - user, group and admin: MaskedEmail, ArchivedItem, AccountSettings, CalendarSettings, PublicKey, MailRule, BlockedSender, SafeSender, and SpamTrainingSample without Create;
    - user and admin: AccountPassword, ApiKey, AppPassword, Passkey, OAuthGrant.
  - Masked addresses: available on any edition since v1.1.1 (section 1).
  - Recover deleted items (`x:ArchivedItem`): available to the owner (Enterprise). M has no pre-check.
    - No OAuth scope except `full` carries `sysArchivedItem*` (it is in none of the scope lists, `scope.rs:236-520@v1.2.4`). An mdmail browser sign-in therefore gets `forbidden`, "You are not authorized to perform this action", even on Enterprise. Only password and app-password sessions can use it.
    - On a server without a licence the text is the Enterprise one.
    - Either way the page shows "Could not load from the server" with S's text (`server_settings.rs:727-735`, `:859`). It is shown, not hidden. That page is outside this scope.
    - v1.2.3 also archives deleted calendar events, contacts, files and Sieve scripts (`stalwart/CHANGELOG.md:55@v1.2.4`).

Status values: present, partial, missing, wrong (present but does the wrong thing).

| area | Bulwark feature (file) | mdmail status + evidence | 1-user value | size |
|---|---|---|---|---|
| security | Change password (`account-security-settings.tsx:37` PasswordChangeSection) | **present**. `security.rs:491-498` rows → Settings > Security (`settings.rs:712` PRIVACY page, part `security`; `server_settings.rs:862-870`). Signs out after the change (`security.rs:748`). Password sessions only. | high | – |
| security | Two-step sign-in (TOTP) set up / on / off (`:190` TotpSection) | **partial**. Secret, setup link, Copy link and code confirm work (`security.rs:500-519`). **No QR code.** B renders one (`account-security-settings.tsx:7,208`). Scanning with a phone is the normal way to set up TOTP. | high | S |
| security | Verification code prompt in the password change form | **present** (`security.rs:496`) | med | – |
| security | App passwords: create with expiry and allowed IPs, shown once, revoke (`:585`, `:410`) | **present** (`security.rs:457-483`, `:516`) | high | – |
| security | API keys (`:598`, AdvancedOnly) | **present**. Shown when S offers them, no advanced gate (`security.rs:518`) | low | – |
| security | Encryption at rest: algorithm, encrypt on append, spam training (`:611`, `:790-801`) | **present** (`security.rs:526-570`). Hidden silently if the load fails (`:956-963`) | med | – |
| security | Public keys (S/MIME or PGP) add and delete, choose one for encryption (`:611`) | **present** (`security.rs:545-568`) | med | – |
| security | "Mail apps" setup: IMAP, SMTP, CalDAV and CardDAV hosts, ports, security, user name (`mail-apps-setup.tsx:12,101-111`, in the Devices section `:1537`) | **missing**. No such rows. The General "mailapp" part is link handling only (`settings.rs:1485-1500`) | med | S |
| security | Link a phone (pairing QR) (`:939` LinkDeviceSection) | n/a. B hides it in desktop builds (`:1532` `!IS_DESKTOP_BUILD`) | – | – |
| security | Passkeys (S `sysPasskey`, user default, `stalwart/crates/common/src/auth/permissions.rs:353@v1.2.4`; added in v1.1.0 and numbered after v1.0.0, so a role created earlier gets it only through `STALWART_UPDATE_ROLE_PERMISSIONS`) | **missing on both sides.** B's only "Passkey" row is app lock (S-keyless-018) | low | M |
| security | Authorised apps / OAuth grants, so a user can see and revoke tokens (S `sysOAuthGrant`, `stalwart/crates/common/src/auth/permissions.rs:354@v1.2.4`; security scope, `scope.rs:500-502@v1.2.4`) | **missing on both sides.** Neither client calls `x:OAuthGrant` (grep) | med | S |
| security | Active sessions or devices list | missing on both sides. S has nothing beyond OAuthGrant | low | – |
| security | Spam training samples (S `sysSpamTrainingSample` get/destroy for users) | missing on both sides | low | S |
| security | Change password or TOTP while signed in with OAuth (S allows it with the security scope) | **missing** (`security.rs:491`). Same in B | med | S |
| security | App lock (PIN or Windows Hello) and lock-after (`app-lock-settings.tsx`) | wont-do (G-031). The OS lock screen covers it | low | – |
| security | Account deletion or self-service data export | n/a. Neither client has it and S offers users no self-delete | – | – |
| security | Account list backup: encrypted list of signed-in accounts, restore on another device (`account-archive-settings.tsx:24`) | **missing**. `device_sync` syncs settings and history, not logins | low | M |
| security | 1.22.1: with OAUTH_ONLY, app passwords and TOTP logins are refused | n/a (B server policy) | – | – |
| security | 1.21.3: wrong TOTP vs refused before code check is told apart on login (#1750) | **partial**. Only the generic text "Wrong username, password or 2FA code" (`app.rs:757`) | low | S |
| identities | Address list: add, edit, delete, set as primary (`identity-manager-modal.tsx`) | **present** (`server_settings.rs:985-1030`, Settings > Addresses & signatures `settings.rs:711`) | high | – |
| identities | Name, Reply-To, Bcc, plain and HTML signature (`identity-form.tsx:209-282`) | **present** (`identities.rs:215-222`, `server_settings.rs:209-247`) | high | – |
| identities | Visual (WYSIWYG) signature editor (`signature-editor.tsx`) | **partial**. HTML source with a preview (G-024; GAPS "Future todos") | med | M |
| identities | 1.22.0: "Offer for new mail" off = reply-only address (`identity-manager-modal.tsx:383`, `lib/reply-only-identities`, `replyOnlyIdentities`) | **missing**. No `replyOnly` anywhere in `src/` | med | S |
| identities | 1.22.0: an address uses another address's signature (`signatures-section.tsx:210-220`, `identity-form.tsx:308`, `signatureSources`) | **missing** (grep) | low | S |
| identities | Signature details for org signatures (`signature-details-section.tsx`) | n/a (organisation feature) | – | – |
| identities | Sub-addressing delimiter and the From helper (`sub-address-helper`) | **present** (`settings.rs:1424-1427`, `identities.rs:417`) | med | – |
| identities | My other addresses (personal) | **present** (`ui/settings_page.rs:1018`, `other_addresses.rs`) | med | – |
| identities | Masked addresses | done (skipped as asked). Not Enterprise-only since S v1.1.1 (section 1) | – | – |
| identities | 1.21.3: a newly added account does not take another account's default sender (#1644) | **present**. Per-login `decode_preferred(…, owner_key)` (`server_settings.rs:205`) | med | – |
| sieve | Rule editor: several conditions and actions, all/any, header, size, regex, reorder, enable, period (`filter-rule-modal.tsx`) | **present** (`rule_settings.rs:243-304`, `filters_x.rs:12`, `server_settings.rs:873-899`) | high | – |
| sieve | 1.21.3: rule dialog counts and lists matching mail, then "Apply to" existing (#1691 area) | **partial**. Preview and apply cover the Inbox only (`rule_settings.rs:233-235`, `:434-452`). B scans more widely | med | S |
| sieve | 1.21.3: **Delivered to** condition (envelope "to") (`lib/jmap/sieve-types.ts:25`, `generator.ts:98,255`) | **wrong**. Not in `FIELDS` (`filters_x.rs:12`). A delivered_to rule written by B (shared metadata) shows as "From" (`rule_settings.rs:247` `unwrap_or(0)`). On any mdmail save it is regenerated as `header :contains "X-Unknown"` (`sieve.rs:330-335`), so the rule silently stops matching | **high** | S |
| sieve | 1.22.0: **Server rules** region (`# --- Server rules (managed outside Bulwark) ---` … `End of server rules`) kept first and listed read-only (`lib/sieve/server-rules.ts:22-23`, `filter-settings.tsx:606-615`, `generator.ts:481`) | **wrong/partial**. M knows only the older `External rules` marker (`sieve.rs:10`). The region is treated as external text, re-emitted after the user's rules, and not listed. A host block list then runs after the auto-reply and the rules | med | S |
| sieve | Raw Sieve script editor (`sieve-editor-modal.tsx`, advanced) | **present** (`server_settings.rs:887-899`) | low | – |
| sieve | Reject only when the server advertises it | **present** (`sieve.rs:415` `action_offered`) | low | – |
| sieve | Quick rules from a message: move sender, domain or list; mark read; tag; block (`quick` menu) | **present** (`ui/window/reader_actions.rs:1021-1050`, `quick_rules.rs:180`) | high | – |
| sieve | 1.21.3: "Add <sender> to a rule", picking any rule (#1713) | **partial**. M merges automatically into a matching single-condition rule (`quick_rules.rs:178-216`). The user cannot pick a rule | low | S |
| sieve | 1.22.0: Stalwart 1.2 "managed" vacation script works with filters (#1849) | **wrong** (H3, ROADMAP): mdmail includes `managed` only when vacation is on (`src/sieve.rs:605`), so server rules and mdmail's filters switch each other off (S's name is `managed`, `stalwart/crates/email/src/sieve/rules/mod.rs:34@v1.2.4`) | high | S |
| sieve | S v1.2.0 server-side mail rules (`x:MailRule`, compiled with the vacation response into the read-only `managed` script; Outlook and EWS rules land there) and junk lists (`x:BlockedSender`, `x:SafeSender`) (`stalwart/CHANGELOG.md:294-298@v1.2.4`). None in Bulwark 1.22.2 (grep) | **missing on both sides.** Rules made in Outlook or by S's WebUI are invisible in M. The lists are ROADMAP S5. Their permissions (numbered after v1.0.0) need `STALWART_UPDATE_ROLE_PERMISSIONS` on an upgraded server. The OAuth `mail` scope covers them (`scope.rs:337-349@v1.2.4`) | med | S read / M edit |
| sieve | 1.22.1: S's own rules still run while the auto-reply answers only some senders (#1862) | not verified (`sieve.rs` audience generation) | med | S |
| vacation | Auto-reply: on/off, audience, dates, subject, text and HTML body (`vacation-settings.tsx`) | **present** (`server_settings.rs:1442-1500`, Settings > Rules & auto-reply `settings.rs:721`) | high | – |
| vacation | Forward while away, keep in Inbox (`vacation-forward.ts`) | **present** (`server_settings.rs` vacation_rows "Forward while away") | med | – |
| vacation | Templates (`vacation-template-picker.tsx`) | **present** (`server_settings.rs:1500` `vacation_template_rows`) | low | – |
| vacation | Out-of-office calendar block (`vacation-calendar-block.tsx`) | deferred (G-022, archive group K) | low | S |
| forwarding | Permanent forwarding (filter "forward" action with keep copy) | **present** (`sieve.rs:394` redirect `:copy`) | med | – |
| quota | Storage usage meter on the Account page (`account-settings.tsx`) | **present** (`server_settings.rs:472-479`, `:986`) | med | – |
| quota | Storage meter in the sidebar | **present** (`ui/window.rs:1857-1872` `refresh_storage`) | med | – |
| notifications | Mail and event notifications, sounds, tone, DND, Inbox-only, badge, all accounts (`notification-settings.tsx`) | **present** (`notify.rs:34`, `app.rs:426-463`, `mail.rs:275`, Settings > Notifications `settings.rs:715`) | high | – |
| notifications | Tone preview (play) | **missing** (parity S-notificationSoundChoice "no preview"). Shown as done | low | S |
| notifications | Notification centre (bell) | **present** (`ui/window/centre.rs`) | med | – |
| notifications | 1.22.2: bell entries open their target and can be dismissed (#1929) | **present** (`centre.rs:211` centre_open, `:246` centre_dismiss) | med | – |
| notifications | 1.22.2: an OS notification closes when its message is read in the app (#1930) | not found (no withdraw in `notify.rs`) | low | S |
| notifications | Push relay URL | deferred (group L) | low | – |
| import/export | Import .eml and .mbox into a folder (`mail-import-dialog.tsx`, `start-import.ts`) | **present** (folder menu `ui/window/folder_menu.rs:271` → `mail_transfer.rs:258`, `mailimport.rs`) | med | – |
| import/export | Export a folder as EML zip or mbox (`mail-export-dialog.tsx`) | **present** (`folder_menu.rs:278` → `mail_transfer.rs:160-225`) | med | – |
| import/export | **Whole-account mail backup** (`mail-backup-settings.tsx`) | **missing (unreachable)**. `mailexport::export_account` (`mailexport.rs:417`) and `export_tree` (`:379`) have no caller (GAPS.md:43) | med | S |
| import/export | Import dedupe and resume (`start-import.ts` `dedupe`, `resume`) | **partial**. Skips messages already in the folder (`mailimport.rs:365`). No resume | low | S |
| import/export | Settings export, import and reset (`about-data-settings.tsx:219,227,284`) | **present** (`settings.rs:1466-1467`, `:1476`) | med | – |
| import/export | Settings sync through Inbox metadata; 1.22.2 Lite/mobile sync (#1967) | **present** (`settings_sync.rs`, `settings.rs:1438-1442`) plus M's own Files device sync | med | – |
| appearance | Light, dark, system | **present**, plus warm and cool (`settings.rs:483`) | high | – |
| appearance | Accent colours including custom (`themes-settings.tsx`) | **present** (`settings.rs:511-515`) | low | – |
| appearance | Built-in theme gallery (7 in `lib/builtin-themes.ts`) and custom theme import | missing (deferred, G-070 / G-070-Later) | low | M |
| appearance | Density, toolbar position and labels, mail layout, sidebar options | **present** (parity S-density etc.; `settings.rs:585,741-742`) | med | – |
| appearance | 1.22.2: every account gets its own colour (#1968) | **partial**. "Tell accounts apart" tint exists (`mail.rs:587`). `showAccountDot` is read with no row (GAPS.md:44). No per-account colour picker | low | S |
| shortcuts | Keyboard shortcuts and the `?` sheet; single-key toggle (`keyboard-shortcuts-modal.tsx`) | **present** (`shortcuts.rs:1`, `ui/window/overlays.rs:802-813`, `a11y.rs:155`) | med | – |
| shortcuts | 1.21.3: shortcuts follow the typed letter on Colemak, Dvorak and AZERTY (#1714) | not verified | low | S |
| a11y | Message text size, min font, override styles, fit width, reading width, underline links, unread counts, toast duration, reduce motion, row action button, reset | **present** (`a11y.rs:133-222`, parity S-* rows) | med | – |
| a11y | Line, letter, word and paragraph spacing; contrast; colour-blind palette | deferred (groups M, N) | low | S |
| a11y | B keys not in parity.csv at all: simple mode, reading mask, large cursor, native scrollbars, colour names, read aloud (rate and voice), announce new mail and row preview, pause animated images, app font, compose font, reduce transparency, open on hover, focus always visible (`accessibility-settings.tsx`, `settings-store.ts:3106-3110`) | **missing**. Listed as retired in `settings.rs:535-541` REMOVED_KEYS with no parity row. "Announce new mail" matters most for screen-reader users | low–med | M |
| a11y | Follow the OS high-contrast and reduce-motion settings | **partial**. Windows only (`a11y.rs:43-81`, `#[cfg(windows)]`). Linux and macOS read defaults | med | S |
| i18n | 34 UI locales (`locales/`, `language-settings.tsx`); 1.22.0 Swedish | **missing**. English only (G-071 wont-do) | med (owner choice) | L |
| i18n | Date format locale | **present** (G-060, `settings.rs:1588`) | low | – |
| i18n | Time-zone picker | wont-do (follows the OS) | low | – |
| onboarding | Password sign-in with server discovery, TOTP field, remember (`components/auth`) | **present** (`ui/signin.rs:154-234`, `security.rs:366-372` code appended to password) | high | – |
| onboarding | OAuth/OIDC sign-in with Stalwart scopes | **present** (`oauth.rs:13-200`) | high | – |
| onboarding | Several accounts: add, switch, sign in again, remove (`account-switcher.tsx`) | **present** (`ui/window/settings_view.rs:30` "Signed-in accounts"; `restore.rs:127`) | high | – |
| onboarding | 1.22.0: an extra account whose session cannot be restored stays listed with "Sign in again" and keeps offline mail (#1444) | **present** (`restore.rs:127-133` ShowForm, kept on this computer) | med | – |
| onboarding | 1.22.2 / 1.21.3: stop sending after S refuses the credentials, to avoid an IP ban (#1966, #1720) | **present** (`jmap.rs:83-86` `rejected` flag, `auth_rejected`) | high | – |
| onboarding | Tour and first-run onboarding (`tour/`) | wont-do (G-085) | low | – |
| onboarding | Forgot-password link, SSO six-digit handoff, login_hint | n/a (B server and admin features) | – | – |
| account | Account facts: email, username, type, server, auth | **present** (`settings.rs:1415-1422`) | low | – |
| templates | Templates: edit, rich body, placeholders, save draft as template; 1.22.2 "Save as template…" from a message (#1908) | deferred (archive group P, G-032..035). The new 1.22.2 entry has no parity row | med | M |

## 2c. Admin (own section)
**Bulwark 1.22.2 has no Stalwart server management UI.** Its `/admin` area manages the Bulwark
deployment itself. The pages are listed in `lib/admin/admin-nav.ts:14-38` and routed in
`app/(main)/admin/[[...segments]]/page.tsx:51-73`: dashboard, settings, auth, branding, policy,
organisation and org-*, plugins, themes, marketplace, version, telemetry, monitoring and logs. Its
logs, monitoring and telemetry pages read Bulwark's own `/api/admin/audit`, `/api/admin/monitoring`,
`/api/metrics` and `/api/admin/telemetry`, not Stalwart. The only places where Bulwark talks to
Stalwart's management API (`x:` objects) are:
- the admin sign-in probe (`x:Tenant/query`, `app/api/admin/auth/route.ts:240-253`)
- automatic OAuth client registration (`x:OAuthClient/query|set`, `app/api/admin/oauth/setup/route.ts:307-320, 500-569`)
- the user's own security settings (`x:AppPassword`, `x:ApiKey`, `x:PublicKey`, `x:AccountPassword`, `stores/account-security-store.ts:435-455, 807-821`)
- deleted-item recovery (`x:ArchivedItem`, `lib/recovery/archived-items.ts`), which is an org feature

CHANGELOG 1.21.2 → 1.22.2 (`CHANGELOG.md:3-440`) adds no Stalwart management. Its admin entries
concern Bulwark: branding button colours, a JMAP server's internal URL, "only as an extra account",
per-scope sidebar apps, the admin password form, and the login rate-limit allowlist. The last
Stalwart-related admin change is in 1.21.3 (`CHANGELOG.md:338`): signing out of the webmail ends the
admin session too.

So, for domains, accounts, queue, DKIM/DNS, reports, logs, metrics and the rest, the reference is
**Stalwart's own WebUI and registry** (`stalwart/crates/registry/src/schema/structs.rs@v1.2.4`; below, `structs.rs:N` means that file at v1.2.4),
which mdmail's Admin already copies (`src/admin.rs:248-249, 270-271` cite the WebUI navigation). In
the table, the "Bulwark feature" column says "none in Bulwark" and names what the server offers.
Admin writes (create and edit of accounts, domains, settings, queue retry and so on) were cut on
purpose (G-080, `docs/FEATURE-CUT.md:25-26`): "changes go through Stalwart's web admin". For those
rows the status is "missing (cut)" and the value is noted, not argued.

Enterprise gating (`stalwart/crates/jmap/src/registry/mod.rs:24-41@v1.2.4`): only **ArchivedItem,
Metric and Trace** need an Enterprise licence. MaskedEmail left the list in v1.1.1. The owner's server
is Enterprise, so everything below is available to them. Without a valid licence (Community, or an
expired licence), only those three are refused.

### How mdmail decides the user is an admin (and how Admin can disappear without a word)

- **What decides it.** mdmail never asks the server whether you are an admin. The Admin rail button
  shows when an **admin API key is stored** for this exact server base and account (`src/ui/window/admin_view.rs:55-61, 68-75`;
  `src/admin.rs:42-49, 65-67`; `src/ui/layout.rs:351-355`). The key is entered under Settings →
  Security → "Stalwart admin" (`src/settings.rs:712, 1480-1483, 1692`) and sent as a Bearer token
  (`src/admin.rs:112-121`). The mail sign-in itself (password or OAuth) is never tried for admin
  rights. Bulwark instead probes the signed-in credential with `x:Tenant/query` (superuser only) or
  uses an `adminAccounts` list (`app/api/admin/auth/route.ts:35-46, 240-253`;
  `lib/admin/jmap-servers.ts:152-164`). Its own comment notes that since Stalwart 1.0.3 a webmail
  token carries only data scopes, so the probe fails even for a superuser (#1611). This still holds
  on v1.2.4: a token without `full` keeps only the permissions its scopes list, and no scope lists
  `sysTenant*` (`stalwart/crates/common/src/auth/access_token.rs:690-699@v1.2.4`,
  `stalwart/crates/common/src/auth/oauth/scope.rs:236-520@v1.2.4`). A separate key
  is therefore the sturdier design.
- **Ways Admin can be hidden with no message:**
  1. **No keystore.** The "Stalwart admin" heading and key row are removed from Settings
     (`src/ui/settings_page.rs:281-285`, `src/ui/settings_page/catalog.rs:119`). There is then no
     way to turn Admin on and nothing says why.
  2. **The key is tied to `(c.base, c.state_key())`.** If the server URL or the account key changes
     (a different discovered base, re-adding the account), `key_in` finds no match and the rail
     button just disappears (`src/admin.rs:42-49`). An older key saved without a server is
     **deleted** when read (`src/admin.rs:44-46`).
  3. **Not synced between computers.** `admin.key` is excluded from device sync
     (`src/device_sync/local.rs:1356`), so a second computer has no Admin until the key is typed in
     again. This is reasonable, but no hint says so.
- **The opposite case.** Any non-empty key shows the tab, even one without admin rights. The pages
  then fail with "This key lacks the permission for that." (HTTP 403) or `NO_PERMISSION` ("You do
  not have permission to do that.") (`src/admin.rs:119-121`, `src/jmap.rs:3633, 3640`).
- **The Dashboard without a valid licence (wrong message; a fallback for the owner).** Admin opens
  on Dashboard → Overview (`src/ui/admin_page.rs:300`, `Nav::Dash(0)`). `x:Metric` is
  Enterprise-only.
  - On the owner's Enterprise server it works. It needs `sysMetricGet` and `sysMetricQuery`, which
    are in the System Administrator role only (`stalwart/crates/common/src/auth/permissions.rs:376-377@v1.2.4`,
    the `else` branch), so an API key with a narrower list is refused with "You are not authorized to
    perform this action". mdmail's "You do not have permission to do that." is right in that case.
  - Without a valid licence (Community, or an Enterprise licence that has expired), Stalwart answers
    with a `forbidden` *method error* ("only available in the Enterprise edition",
    `stalwart/crates/jmap/src/registry/mod.rs:37-40@v1.2.4`). mdmail maps only `unknownMethod` to its
    Enterprise note (`src/dashboard.rs:731`), so it shows "You do not have permission to do that.",
    wrongly blaming the key, on the first page you see. All 11 dashboard pages are affected.
  - Metric ids (ROADMAP S2): of the names in `src/dashboard.rs:473-498`, all are valid v1.2.4
    `MetricType` names except `sieve.connection-start`. It is `manage-sieve.connection-start`
    (`stalwart/crates/trc/src/event/enums_impl.rs:7793@v1.2.4`), used at `src/dashboard.rs:478, :535`.
    The server drops unknown names from the filter without an error
    (`stalwart/crates/jmap/src/registry/mapping/telemetry.rs:392-407@v1.2.4`), so the ManageSieve
    connections line on the Network tab is always empty.

Status: present = reachable in mdmail's UI; partial; missing; wrong; n/a = not applicable to a
desktop client. Value is for a single self-hosting admin.

| Area | Bulwark feature (file) / what the server offers | mdmail status, with evidence | Single-admin value | Size |
|---|---|---|---|---|
| Access / gating | Admin sign-in for a Stalwart superuser via an `x:Tenant/query` probe, plus a listed `adminAccounts` (`app/api/admin/auth/route.ts:240-253`; `_pages/_admin-accounts-section.tsx:37`) | **partial**: a separate admin API key in Settings → Security (`src/settings.rs:1480-1483`); the rail shows only if a key is stored (`src/ui/window/admin_view.rs:55-61`); no probe of what the key can do; hidden with no message when there is no keystore (`src/ui/settings_page.rs:283`) | high | S |
| Access / gating | Admin session ends with the webmail sign-out (CHANGELOG 1.21.3 `CHANGELOG.md:338`) | **present**: `admin_reset` on session or account change (`src/ui/window/admin_view.rs:78-86`); `clear_saved_key` on sign-out of a login (`src/admin.rs:81-87`) | med | - |
| Access / gating | Admin key or permission check before showing the tab (`route.ts:240-253`) | **missing**: any key shows the tab, and errors only appear per page (`src/admin.rs:119-121`) | med | S |
| Dashboard / metrics | none in Bulwark (its dashboard is about Bulwark: `_pages/dashboard.tsx`, `/api/admin/telemetry`); server: `x:Metric`, **Enterprise** (`stalwart/crates/jmap/src/registry/mod.rs:27@v1.2.4`) | **present** on Enterprise (the owner's server): 11 metric pages × 4 ranges (`src/dashboard.rs:473-499, 708-735, 740-744`; side nav `src/ui/admin_page.rs:76-82`) | med | - |
| Dashboard / metrics | (as above) | **wrong** without a valid licence (Community or expired): `forbidden` becomes "You do not have permission to do that." instead of the Enterprise note (`src/dashboard.rs:731`, `src/jmap.rs:3640`). Does not affect the owner while the licence is valid | low for the owner (fallback; it is the landing page if the licence lapses) | S |
| Dashboard / metrics | metric id | **wrong**: `sieve.connection-start` is not a v1.2.4 metric; it is `manage-sieve.connection-start` (`src/dashboard.rs:478, :535`; `stalwart/crates/trc/src/event/enums_impl.rs:7793@v1.2.4`). The ManageSieve connections line is always empty | low | S |
| Dashboard / overview counts | none in Bulwark; server: `x:*/query calculateTotal` | **unreachable dead code**: the overview tiles branch (`src/admin.rs:308-317`) has no nav entry (`SECTIONS` `src/admin.rs:435-438`; Nav is only Dash or Sec, `src/ui/admin_page.rs:76-79`). Dashboard Overview adds the account and domain counts instead (`src/dashboard.rs:715-721`) | low | S |
| Accounts | none in Bulwark; server: `x:Account` User/Group/Resource (`structs.rs:12-16, 7736`; Resource accounts for rooms and equipment came in v1.2.0) | **present (list)**: name@domain, domain, type, quota (`src/admin.rs:205-215`) | high | - |
| Accounts: quota column | server: `quotas: VecMap<StorageQuota,u64>` (`structs.rs:7754`; the disk limit is the `maxDiskQuota` key, `stalwart/crates/registry/src/schema/enums.rs:3536@v1.2.4`) | **wrong** (still true on v1.2.4): reads `x["quota"]`, which does not exist, so the Quota column is always empty (`src/admin.rs:215`). Read `quotas.maxDiskQuota` | med | S |
| Accounts: detail (aliases, roles, groups, used quota, encryption at rest) | none in Bulwark; server: `aliases`, `roles`, `memberGroupIds`, `encryptionAtRest` (`structs.rs:7744-7768`) | **missing**: rows cannot be opened (`open_action` handles only actions, `src/ui/admin_page.rs:480-482`) | med | M |
| Accounts: create, edit, delete, reset password | none in Bulwark; server: `x:Account/set` | **missing (cut, G-080)** (`docs/FEATURE-CUT.md:26`) | med (in the WebUI) | L |
| Aliases / catch-all | none in Bulwark; server: `Account.aliases`, `Domain.catchAllAddress`, `Domain.aliases` (`structs.rs:7755, 3290, 3268`) | **missing** (read and write) | med | S read / M write |
| Domains | none in Bulwark; server: `x:Domain` (`structs.rs:3266`) | **present (list)**: name and description only (`src/admin.rs:217-221`) | high | - |
| Domains: DNS records / zone file | none in Bulwark; server: `dnsZoneFile` on `x:Domain/get` by default (`stalwart/crates/jmap/src/registry/get.rs:425-431@v1.2.4`) | **missing**: mdmail already *receives* it (a `get` with no properties, `src/admin.rs:135-143`) but drops it. No view or copy | **high** (setting up and checking DNS is the main single-admin chore) | S |
| Domains: DKIM / cert / DNS management mode, enable flag, sub-addressing, relaying | none in Bulwark; server: `dkimManagement`, `certificateManagement`, `dnsManagement`, `enable` (`structs.rs:3269-3294`) | **missing** (no detail view) | med | S read |
| DKIM signatures | none in Bulwark; server: `x:DkimSignature` (`structs.rs:1586`) | **missing** (read and write); only "DKIM key rotation" tasks show (`src/admin.rs:338`) | med | S read |
| TLS certificates / ACME | none in Bulwark; server: `x:Certificate` with `notValidAfter` and `issuer` (`structs.rs:1226-1229`), `x:AcmeProvider` (`structs.rs:41`) | **partial**: the "Reload TLS certificates" action (`src/admin.rs:407`) and AcmeRenewal tasks (`src/admin.rs:337`). No certificate list or expiry | **high** (an expired certificate breaks IMAP, SMTP and JMAP) | S |
| Delivery queue | none in Bulwark; server: `x:QueuedMessage` (`structs.rs:5672`) | **present**: recipients, from, next retry, size (`src/admin.rs:222-228`); count on the nav (`src/ui/admin_page.rs:670`) | high | - |
| Queue: per-recipient status and last error | server: `recipients{..}.status`, `retryCount`, `expires`, `queueName` (`structs.rs:5683, 5697-5709`) | **missing**: only recipient addresses are shown (`src/admin.rs:225`); the *reason* a mail is stuck cannot be seen | **high** | S |
| Queue: delete (cancel) | server: `x:QueuedMessage/set destroy` | **present**: press Delete twice (`src/ui/admin_page.rs:458-477`; `src/admin.rs:528-530`) | med | - |
| Queue: retry now / reschedule | server: `x:QueuedMessage/set` update | **missing (cut, G-080 "queue retry")** | med | S |
| Queue: pause / resume | server: `x:Action` PauseMtaQueue / ResumeMtaQueue | **present** (`src/admin.rs:415-416`) | med | - |
| Server actions (reload, caches, update apps) | server: all 11 `x:Action` variants (`registry schema Action`) | **present**: all 11, each confirmed (`src/admin.rs:405-417`; `src/ui/admin_page.rs:480-512`) | med | - |
| DMARC troubleshooting / spam classify | server: `x:Action` TroubleshootDmarc, ClassifySpam | **present**: forms with a raw message area (`src/admin.rs:441-457`; `src/ui/admin_page.rs:483-489`) | med | - |
| Logs | none in Bulwark (`_pages/logs.tsx` is Bulwark's own audit log); server: `x:Log` (`structs.rs:4179`) | **present**: newest 200, with time, level, event and details (`src/admin.rs:230-237`) | high | - |
| Logs: filter by level or event, search, more than 200 | server: `x:Log/query` filters | **missing**: a fixed 200, no filter (`src/admin.rs:231`) | med | S |
| Tracing (per-message trace) | none in Bulwark; server: `x:Trace`, **Enterprise** (`stalwart/crates/jmap/src/registry/mod.rs:27@v1.2.4`) | **missing** | low–med (available on the owner's Enterprise server) | M |
| DMARC reports received | none in Bulwark; server: `x:DmarcExternalReport` (`structs.rs:1613`) | **present (list)**: reporter, received, period, expires (`src/admin.rs:239-247`) | med | - |
| DMARC report detail (records: source IPs, pass or fail) | server: `report` body | **missing**: rows cannot be opened (`src/ui/admin_page.rs:480-482`); the list alone tells little | med | M |
| TLS-RPT reports received | none in Bulwark; server: `x:TlsExternalReport` (`structs.rs:7376`) | **missing** | med | S |
| ARF (abuse) reports received | server: `x:ArfExternalReport` (`structs.rs:595`) | **missing** | low | S |
| Outgoing DMARC/TLS reports | server: `x:DmarcInternalReport`, `x:TlsInternalReport` (`structs.rs:1633, 7417`) | **missing** (only the report-building tasks show, `src/admin.rs:330-331, 342-343`) | low | S |
| Tasks (scheduled, failed, index queue) | none in Bulwark; server: `x:Task`, `x:IndexQueueStatus` | **present** (`src/admin.rs:185, 250-269`) | med | - |
| Cluster nodes and roles | none in Bulwark; server: `x:ClusterNode`, `x:ClusterRole`, `x:Coordinator` | **present** (`src/admin.rs:270-300`) | low (single node) | - |
| Blocked IPs (fail2ban-style bans) | none in Bulwark; server: `x:BlockedIp` with reason and expiry (`structs.rs:914-920`), `x:AllowedIp` (`structs.rs:433`) | **partial**: only the "Reload blocked IPs" action (`src/admin.rs:409`). No list, no unblock (that would be a write) | **high** (locking yourself out is the common self-host incident) | S read / S unblock |
| Spam filter settings and rules | none in Bulwark; server: `x:SpamSettings`, `x:SpamRule`, `x:SpamDnsbl*` (`structs.rs:6766, 6684, 6561`) | **missing (cut, settings editor)** | low | L |
| Spam training samples | server: `x:SpamTrainingSample` (`structs.rs:6827`) | **missing (cut, G-080 "spam training")** | low | M |
| Server settings editor (listeners, MTA stages, stores, ...) | none in Bulwark; server: about 80 singleton or config `x:` types | **missing (cut)** | low (done in the WebUI) | L |
| Roles and permissions | none in Bulwark; server: `x:Role` (`structs.rs:5894`) | **missing**; only cluster roles are shown | low | S |
| Groups / mailing lists | server: `GroupAccount`, `x:MailingList` (`structs.rs:3653, 4402`) | Groups **present** as rows in Accounts (type "Group", `src/admin.rs:215`); lists **missing**. Mostly team features (archived scope) | low | - |
| OAuth clients | Bulwark registers its own clients in Stalwart (`app/api/admin/oauth/setup/route.ts:307-320, 500-569`) | **n/a**: mdmail registers a client dynamically on each sign-in (`src/oauth.rs:160-176`); no OAuth client list for the admin (`x:OAuthClient`, `structs.rs:5325`) | low | S |
| API keys / app passwords (own account) | `stores/account-security-store.ts:435-455, 807-821` | **present**: Settings → Security, "API keys" and "App passwords" (`src/security.rs:66-85`; `src/ui/settings_page.rs:3327`). Not linked to the admin key field, so there is no "create a key and use it for Admin" path | med | S |
| Licence / Enterprise status | none in Bulwark; server: `x:Enterprise` singleton (`structs.rs:3458`, needs `sysEnterpriseGet`) | **missing**: would show the licence and its expiry, and explain the dashboard if the licence lapses | med | S |
| Version / update of the server's web apps | Bulwark `version` page is about Bulwark (`_pages/version.tsx`); server: `x:Action UpdateApps` | **present** as an action (`src/admin.rs:410`); the server version is not shown | low | S |
| Link to Stalwart web admin (where every write goes, per FEATURE-CUT) | n/a | **missing**: no "Open web admin" link anywhere (searched for "web admin", "webadmin" and "/admin": none in the UI) | **high** (the documented fallback for every cut write) | S |
| Deleted item recovery | `lib/recovery/archived-items.ts` (`x:ArchivedItem`, **Enterprise**, available to the owner) | out of scope here: the admin-wide (org) recovery is an archived team feature. The user's own Recover deleted items page is in Settings (section 2b) | low | - |
| Bulwark-deployment admin: branding, policy, org-*, plugins, themes, marketplace, telemetry, monitoring, audit logs, JMAP servers (`page.tsx:51-73`) | Bulwark only | **n/a** to a desktop client (plugins cut; org features archived) | - | - |

Top admin gaps:
1. **Show each domain's DNS records (`dnsZoneFile`).** It is already in the `x:Domain/get` answer
   mdmail fetches (`stalwart/crates/jmap/src/registry/get.rs:425-431@v1.2.4`, `src/admin.rs:217-221`). A read-only detail view with Copy. S.
2. **Show why a queued message is stuck**: per-recipient status, last error, retry count and expiry
   (`structs.rs:5697-5709`) in the Queue table or a detail view (`src/admin.rs:222-228`). S.
3. **Dashboard fallback and metric id**: map `forbidden` with the Enterprise text to the
   Enterprise note (`src/dashboard.rs:731`), or open Admin on Domains or Queue when `x:Metric` is
   refused. This only matters if the owner's licence lapses: on their Enterprise server the
   dashboard works. Also rename `sieve.connection-start` to `manage-sieve.connection-start`
   (`src/dashboard.rs:478, :535`). S.
4. **Certificates and blocked IPs as read-only lists**: `x:Certificate` with its expiry date
   (`structs.rs:1226-1229`) and `x:BlockedIp` with reason and expiry (`structs.rs:914-920`). Unblock
   is the one write worth reconsidering. S each.
5. **An "Open Stalwart web admin" link, and an admin key that explains itself**: a link in Admin
   (every write is sent there by FEATURE-CUT, but there is no link). Check the key on entry (one
   `x:Tenant/query` or `x:Domain/query`), say when the keystore is missing instead of hiding the
   row (`src/ui/settings_page.rs:283`), and say when a stored key no longer matches the server URL
   (`src/admin.rs:42-49`). S.

Also worth noting: the Quota column is always empty (`quota` vs `quotas`, `src/admin.rs:215`), S;
DMARC and TLS report detail and the TLS-RPT list, S–M; log filters, S.

## 3. Top 15 gaps, ranked (single user on their own Stalwart; admin included)

| # | Gap | Why it ranks here | Size |
|---|-----|-------------------|------|
| 1 | **Sieve "Delivered-to" condition**: a Bulwark-written rule shows as From and is rewritten to `header :contains "X-Unknown"` on any mdmail save (src/sieve.rs:330-335, src/filters_x.rs:12, src/rule_settings.rs:247) | Wrong: silently breaks existing rules when both clients are used | S |
| 2 | **Masked addresses**: find the cause on the owner's server (section 1; most likely an OAuth session without the Stalwart scopes). Never hide silently: say "sign in again" when the scopes are missing. Gate the composer's "New masked address…" and the search hits the same way. Add the 1.22.0 domain picker (section 1) | The owner's report; looks broken today | S |
| 3 | **Answering invitations you receive** (Accept/Maybe/Decline drawn at src/ui/calendar_page.rs:3040, no-op at src/ui/window/calendar_view.rs:793) | A single user still gets invites; buttons that do nothing are worse than none. Archived group D, flagged as a clear single-user miss | M |
| 4 | **Server-rules region** (Bulwark 1.22.0 `lib/sieve/server-rules.ts`): M only knows "External rules" (src/sieve.rs:10), moves the block after user rules and vacation | Reorders server-managed rules on save | S |
| 5 | **TOTP setup QR code** (src/security.rs:500-503 shows only secret and link) | Setting up 2FA from a desktop app needs the phone to scan | S |
| 6 | **Event editor fields from 1.21.3-1.22.1**: status (tentative/cancelled), meeting link, overlap warning, default length, half-hour click | Everyday calendar use | S each |
| 7 | **Admin: Quota column always empty** (`quota` vs `quotas.maxDiskQuota`, src/admin.rs:215) and **ManageSieve metric id** (`sieve.connection-start`, src/dashboard.rs:478). Fallback only: without a valid licence the dashboard says "You do not have permission" (src/dashboard.rs:731 only matches unknownMethod; the server answers forbidden with the Enterprise text) | Wrong in Accounts on any server. The dashboard message does not affect the owner's Enterprise server while the licence is valid | S |
| 8 | **Contact categories**: no assign/rename/delete; Settings "Categories" is an empty heading (src/contacts.rs:710,717 no caller) | Visible empty section | S |
| 9 | **Whole-account mail backup**: `mailexport::export_account` (src/mailexport.rs:417) has no entry point | Code exists; cheap; backup matters for a self-hoster | S |
| 10 | **Admin: domain DNS records and queue failure details** (dnsZoneFile already fetched; per-recipient status/last error) | What a self-hosting admin actually looks up | S |
| 11 | **Mail-apps setup panel** (IMAP/SMTP/DAV hosts and ports next to App passwords) | Pairs with app passwords to set up a phone | S |
| 12 | **Unreachable calendar/files backends**: export event as .ics (src/calendar.rs:1154), Files copy/paste/duplicate (src/files.rs:863-921) | Code already written | S |
| 13 | **Event attachments** (Bulwark 1.22.0) and **create event from a message** (1.22.0) | New reference features | M |
| 14 | **Reply-only addresses ("Offer for new mail")** and shared signature source (1.22.0) | Alias-heavy single users | S |
| 15 | **OS high-contrast / reduce-motion on Linux and macOS** (src/a11y.rs:43-81 Windows only); OAuth grants list/revoke (Stalwart `x:OAuthGrant`, neither client has it) | Platform parity now that work moved to Linux; security hygiene | S / S-M |

Not ranked but noted: local/home-network ICS feeds always refused (B 1.22.1 has an allow list); own calendars lack a sidebar right-click menu; contact editor lacks nickname/middle/suffix/department/IM; notification tone has no preview; about 15 Bulwark accessibility keys retired in REMOVED_KEYS (src/settings.rs:535-541) with no parity row; Encryption at rest hides silently on load error (src/security.rs:956-963); admin key gating hides Admin silently (no keystore, URL change, second computer).

## 4. parity.csv rows marked done that are actually missing, unreachable or wrong

Masked addresses: **G-026** (identities, done) is reachable on Stalwart v1.1.1 or later (any edition) and on Inbuxa. It is hidden with no explanation when the session has no `urn:stalwart:jmap`, which on v1.2.4 means an OAuth sign-in without the Stalwart scopes. Before v1.1.1 it was also hidden on a server without a licence. Meanwhile the composer From menu still offers "New masked address…" and settings search still lists it (section 1). Keep as done, but add a row for the explanation and one for the 1.22.0 domain picker.

### Calendar, contacts, files
- **G-107** (contacts, done) claims "... duplicates and merge, directory": the directory was deleted (docs/ARCHIVE.md group R, N-002 cut). Row text is wrong; split or reword.
- **G-099** (calendar, done) says the editor supports "time zones": there is no zone picker (src/ui/calendar_editor.rs:12 "Not here: the time zone picker"); zones are only kept/shown. Should be partial or reworded.
- **G-106** (calendar, done) lists "find a time" which is cut (G-009 wont-do, FEATURE-CUT). Reword.
- **G-003** (calendar, done) cites src/ui/calendar_page.rs:1933; that line is now menu key handling, not the all-day cap (stale cite; feature lives at the AllDayToggle/AllDayMore hits, calendar_page.rs:227).
- **Settings > Contacts "Categories"** (ui/settings-schema.json:1853, "Rename or delete contact categories"): no parity row, but the section is an empty header; `contacts::rename_keyword`/`delete_keyword` (src/contacts.rs:710,717) have no caller. Add a row as missing.
- **RSVP**: calendar_page.rs draws Accept/Maybe/Decline in details and the event menu (:3040-3071, :3131-3137) whenever `rsvp_of` has the event, but window/calendar_view.rs:793 makes `Act::Rsvp` a no-op. If `rsvp_of` is ever filled the buttons silently do nothing; archive D says the actions were removed. Check that the buttons can't appear (dead UI) or remove them.
- No row exists for: event .ics export (backend at src/calendar.rs:1154, unreachable), Files copy/paste/duplicate (src/files.rs:863-921, unreachable). GAPS lists them; parity.csv should too.

### Account, security, rules and the rest
- **G-108** (sieve, done): its "header, size and regex" claim holds. The wording implies full rule parity, but the Delivered-to condition (B 1.21.3) is absent, and a B rule that uses it is rewritten to `header :contains "X-Unknown"` on any mdmail save (`sieve.rs:330-335`, `filters_x.rs:12`, `rule_settings.rs:247`). This is data-breaking, not just missing.
- **G-028** (TOTP, done) and S-keyless-011/012: no QR code for setup, only the secret and link (`security.rs:500-503`). Better called partial.
- **S-notificationSoundChoice** (done): its own note says "(no preview)". B plays a preview, so partial.
- **G-021** (vacation, done): works, but the cited lines are stale (`server_settings.rs:1584, 1647`). The rows are now at `server_settings.rs:1442-1500`. S-keyless-041..048 cite 1400-1447, also off.
- **G-023** (identities, done): `server_settings.rs:858-880` is now the security and filters code. Identities are at `server_settings.rs:985-1030`. Stale reference only.
- **G-030** (encryption at rest, done): reachable, but any load error hides the section with no message (`security.rs:956-963`). Note only.
- No row marked done in this scope is fully unreachable. The unreachable code here (whole-account export, `mailexport.rs:417`) has **no parity row**; B's `mail-backup-settings.tsx` should get one, marked missing.
- Rows missing from parity.csv (they should exist): Delivered-to condition; Server rules region; reply-only addresses ("Offer for new mail"); shared signature source; mail-apps setup; whole-account mail backup; account-list archive; the B accessibility keys in REMOVED_KEYS; Save message as template (1.22.2).

### Admin
**None.** `spec/parity.csv` has exactly one admin row, **G-080** (line 93, `wont-do`, "admin writes
cut"). No row is marked `done` for anything admin-related. Two things in that file are off:
- **G-080's source column** says "admin/; Stalwart WebUI". Bulwark 1.22.2's `admin/` has none of
  those features (no accounts, domains, DKIM, queue or spam pages), so the only real source is the
  Stalwart WebUI.
- **No row tracks the admin views that were kept**: dashboard, Accounts, Domains, Queue, Logs,
  DMARC, Tasks, Cluster, Actions. G-080's note says "the read-only views and the Actions tab stay",
  but none of them has its own row. So the wrong Quota column (`src/admin.rs:215`) and the wrong
  no-licence dashboard message (`src/dashboard.rs:731`) have no row that could catch them.
- **GAPS.md** mentions admin only as "admin writes" in the cut list (`GAPS.md:87`). Nothing in it is
  stale for admin. **ROADMAP S2** (`ROADMAP.md:54`, check the metric ids against 1.2.x) is still
  open. Checked against v1.2.4 (`MetricType::parse`, `stalwart/crates/trc/src/event/enums_impl.rs:7597@v1.2.4`; e.g. `queue.message-queued` at :7843). Every id in `src/dashboard.rs:473-498` exists except `sieve.connection-start`, which should be `manage-sieve.connection-start` (:7793). With that fixed, S2 can close.
