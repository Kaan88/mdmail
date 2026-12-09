# Stalwart v1.2.4 release check for mdmail (from source, 2026-12-09)

Source: upstream tag `v1.2.4` (efe45e2). Stalwart paths are `stalwart/<path>@v1.2.4`; mdmail paths are
repo-relative at main 50e47e14. CHANGELOG walked from 0.16.27 to 1.2.4 (`stalwart/CHANGELOG.md@v1.2.4:1-670`).
Nothing was built or run; "live" means it still needs a check against the owner's server.

Scope used for ranking: one person, own accounts, owner runs current Stalwart **Enterprise**,
signs in with OAuth (mdmail requests `security` + `settings`, never `full`) or with a password/app password.

---

## 0. Summary table (ranked)

| # | Kind | Rank | Size | Item |
|---|------|------|------|------|
| H1 | FIX | High | S | Recover deleted items lists events/contacts/files/scripts as "(no subject)" mail rows, and draws only the newest 300 (`take(300)`) |
| H2 | FIX | High | S | Under OAuth, `x:ArchivedItem` is refused (no OAuth scope grants it); the page shows a bare "no permission" |
| H3 | FIX | High | S–M | Any write to the server's managed script (WebUI rules, Outlook/EWS rules, junk lists, S5) activates `managed` and silently switches mdmail's filter script off, and vice versa |
| H4 | CHANGE | High | S | send-guard premise is false since v1.2.0: `EmailSubmission/set` checks `ifInState` and returns `stateMismatch`; the live test asserts the opposite and the comments/PLAN are wrong |
| M1 | FIX | Medium | S | Dashboard: `sieve.connection-start` doesn't exist (it's `manage-sieve.connection-start`); every other id (89/90) is valid, so S2 is a one-line fix |
| M2 | FIX | Medium | S | Admin Accounts "Quota" column is always empty: there's no `quota`; use `quotas.maxDiskQuota` + `usedDiskQuota` |
| M3 | FIX | Medium | S | Signature cap 2047 bytes is stale: v1.2.2 default is 100 KB (`maxSignatureSize`) |
| M4 | ADD | Medium | S | Gate sections on `GET /api/account` (`permissions`, `edition`), not on probes and error text |
| M5 | ADD | Medium | S–M | S4 Connected apps (`x:OAuthGrant`), confirmed |
| M6 | ADD | Medium | S–M | S5 Blocked/safe senders, confirmed but **needs H3 first** |
| M7 | ADD | Medium | S–M | S6 `MDN/send` / `MDN/parse`, confirmed (no Sent copy; server enforces RFC 8098 rules) |
| M8 | CHANGE | Medium | S | Retry once on `stateMismatch` for the normal send (now a definite "nothing sent") |
| L1–L16 | mixed | Low | S–L | see §4 |

---

## 1. S2–S8 re-checked against source

### S2 (check): metric ids, `x:Metric` (dashboard.rs:679-687): **mostly fine; one id wrong**
- The 1.0.1 rename (`stalwart_*`/`stalwart.*`) applies to the **OTLP/Prometheus exporters only**. `x:Metric` records carry
  `trc::MetricType` ids in dotted-kebab form (`stalwart/crates/registry/src/schema/structs.rs@v1.2.4:4659-4690`,
  `metric: trc::MetricType`), parsed by `MetricType::parse` (`stalwart/crates/trc/src/event/enums_impl.rs@v1.2.4:7592ff`).
- I diffed all 90 metric ids in `src/dashboard.rs` against the 402 names in `MetricType::parse`: **89 match.** The one that doesn't is
  `sieve.connection-start` (`src/dashboard.rs:478`, `:535`), which should be `manage-sieve.connection-start`
  (`stalwart/crates/trc/src/event/enums_impl.rs@v1.2.4:7793`).
- Unknown names are dropped without an error (`filter_map(... MetricType::parse)`,
  `stalwart/crates/jmap/src/registry/mapping/telemetry.rs@v1.2.4:392-405`), so the ManageSieve series is just empty.
- Filters `timestamp*` / `metric` (array) / `nodeId` match what mdmail sends (`telemetry.rs@v1.2.4:369-417`).
- `x:Metric` and `x:Trace` are **Enterprise-only at runtime** (`stalwart/crates/jmap/src/registry/mod.rs@v1.2.4:24-41`). The refusal is a
  method-level `forbidden` with "only available in the Enterprise edition", not `unknownMethod`. So `src/dashboard.rs:739` shows
  the generic "no permission" text on Community. That doesn't matter on the owner's Enterprise server (Low, L9).
- S2 becomes "fix one id" (S, Medium: one dashboard series is silently empty).

### S3: restore events, contacts, files, Sieve scripts via `x:ArchivedItem`: **accurate, but mdmail already lists them wrongly (see H1)**
- `ArchivedItem` is a tagged enum `@type` ∈ `Email | FileNode | CalendarEvent | ContactCard | SieveScript`
  (`stalwart/crates/registry/src/schema/structs.rs@v1.2.4:567-575`). Fields by type:
  - Email: `from, subject, receivedAt, size`
  - FileNode: `name, createdAt`
  - CalendarEvent: `title, startTime, createdAt`
  - ContactCard: `name, createdAt`
  - SieveScript: `name, createdAt`
  - All types: `accountId, archivedAt, archivedUntil, blobId` and `status`.
- `/set` accepts only `status: "requestRestore"` and/or a future `archivedUntil`. Creating is refused
  (`stalwart/crates/jmap/src/registry/mapping/archived_item.rs@v1.2.4:42-90`).
- `/query`: there's no type filter, and the only sort is `id`. A non-Impersonate `accountId` filter is accepted and ignored
  (`archived_item.rs@v1.2.4:316-371`). So the `unsupportedFilter` fallback at `src/server_settings.rs:731-733` is dead code on 1.2.4 (harmless).
- Permissions: `sysArchivedItem{Get,Update,Destroy,Query}`, in the default user role (`stalwart/crates/common/src/auth/permissions.rs@v1.2.4:337-348`).
  They aren't in any OAuth scope except `full` (H2).
- Size: S (rendering per `@type`, sort, labels). Rank it with H1.

### S4: connected OAuth apps: **accurate**
- `x:OAuthGrant` fields: `accountId, clientId, clientHash, clientName, clientKind, scopes, remoteIp, createdAt, lastUsedAt, generation, pending`
  (`stalwart/crates/registry/src/schema/structs.rs@v1.2.4:5354-5375`).
- Methods: `/get`, `/query`, `/set` **destroy only** (create and update are `unreachable!`, `stalwart/crates/registry/src/schema/properties_impl.rs@v1.2.4:7063,7193,7352,7540,7728`).
- Permissions `sysOAuthGrant{Get,Query,Destroy}`: default user role (`permissions.rs@v1.2.4:350-357`) and the OAuth `security` scope
  (`stalwart/crates/common/src/auth/oauth/scope.rs@v1.2.4:482-502`). mdmail's OAuth sign-in already has that scope.
- Since 1.2.3, revoking a grant ends its open sessions. Mark mdmail's own grant (match `clientId` to `Tokens.client_id`) and ask before revoking it.
- Each new sign-in creates a new grant (`stalwart/crates/common/src/auth/oauth/grant.rs@v1.2.4:290-330`). Old ones are pruned only when idle past the
  refresh expiry (`:332-370`), so the list will show several "mdmail" rows. Revoke the previous one on re-sign-in (L3).
- Size S–M, Medium.

### S5: blocked / safe senders: **accurate, with a design hazard (H3)**
- `x:BlockedSender` and `x:SafeSender` both have `{ address }` only (`structs.rs@v1.2.4:925`, `:5998`). They're **not stored objects**: they live inside the
  managed Sieve script (`stalwart/crates/jmap/src/registry/mapping/sender_list.rs@v1.2.4:21-80`).
- Methods: `/get`, `/query` (filter `address` equal = substring match; sort `id`/`address`), `/set` create + destroy. Update is refused
  ("remove the entry and add a new one", `sender_list.rs@v1.2.4:56`). A duplicate returns `alreadyExists` with `existingId`, and a full list returns `overQuota` (`:198-206`).
- Effect: a blocked sender goes to Junk + `stop`; a safe sender gets `addflag $notjunk`, but **only when the sender is authenticated**. Both are emitted before the rules
  (`stalwart/crates/email/src/sieve/rules/emit.rs@v1.2.4:309-363`).
- Permissions: `sysBlockedSender{Get,Create,Destroy,Query}` and the same for SafeSender. They're in the default user role (`permissions.rs@v1.2.4:337-348`) and in the OAuth **mail** scope
  (`scope.rs@v1.2.4:342-349`). On a server upgraded from before 1.2.0 they're missing until a restart with `STALWART_UPDATE_ROLE_PERMISSIONS=true`. The roadmap note is right; M4 would detect it.
- **Before building this, fix H3**: the first create activates `managed` and deactivates mdmail's filters script.
- Size S–M (S once H3 is done), Medium.

### S6: MDN: **accurate**
- Capability `urn:ietf:params:jmap:mdn` (`stalwart/crates/jmap-proto/src/request/capability.rs@v1.2.4:108,368,583`), methods `MDN/send` and `MDN/parse`
  (`stalwart/crates/jmap-proto/src/request/method.rs@v1.2.4:253-254`).
- It's in the account capabilities when the account has `jmapEmailSubmissionCreate` and the token has the OAuth **mail** scope. Only owned accounts get it
  (`stalwart/crates/jmap/src/api/session.rs@v1.2.4:68-80,204-206,257`).
- `MDN/send` (`stalwart/crates/jmap/src/mdn/send.rs@v1.2.4`):
  - Needs `identityId`; the identity's address must be owned (`:70-143`).
  - Refuses with `mdnAlreadySent` when `$MDNSent` is set (`:174-178`), `notFound` when there's no `Disposition-Notification-To` (`:215-221`), and `forbidden` for reports (`:224-230`).
  - Applies the RFC 8098 automatic-mode rule: a single DNT address matching the Return-Path (`:233-240`).
  - Queues without a Sent copy (`:305-345`) and supports `onSuccessUpdateEmail` (`:347-380`).
- Differences from `src/mdn.rs:229-277`:
  - mdmail keeps a copy in Sent. The server doesn't. That's a product choice.
  - mdmail's automatic receipts skip the server's RFC 8098 check.
  - The header comment `src/mdn.rs:1-4` ("Stalwart has no `urn:ietf:params:jmap:mdn`") is stale.
- `MDN/parse` (`stalwart/crates/jmap/src/mdn/parse.rs@v1.2.4`) can show incoming receipts.
- Size S–M, Medium. Keep the hand-built path for servers without the capability.

### S7: blob `Range` / `ETag`: **accurate**
- A single `Range` returns 206 with `Content-Range`, an unsatisfiable one returns 416, and `If-Range` is checked against a strong ETag (`stalwart/crates/http/src/request.rs@v1.2.4:225-250`; CHANGELOG 1.2.2).
- Only one range per request. Size S, Low (one user, large Files downloads only).

### S8: `x:CalendarSettings` / `x:MailRule`: **accurate; sizes stand**
- `x:CalendarSettings` is a singleton `{ workingHours: { enable, timeZone, slots: [{ days, start, end }] } }`
  (`structs.rs@v1.2.4:1212`, `:7822-7838`; `stalwart/crates/jmap/src/registry/mapping/calendar_settings.rs@v1.2.4:23-140`).
- Permissions `sysCalendarSettings{Get,Update}`, OAuth **settings** scope (`scope.rs@v1.2.4:504-508`).
- The server uses it for iTIP free/busy `BUSY-UNAVAILABLE` and in `Principal/getAvailability`. mdmail's grid hours
  (`calendarDayStartHour`, `src/calendar.rs:146-224`) are local only. Syncing them is M, Low (Find a time is cut).
- `x:MailRule` `{ name, isEnabled, position, conditions{matchAll,matchAny,matchNone}, actions }` (`structs.rs@v1.2.4:4213`, `:4289ff`).
  Outlook/EWS rules are stored as MailRules (1.2.0). L, Low. If it's ever done, it removes H3 at the root.
- Passkeys (`x:Passkey`, `x:Passkey/registrationOptions`) stay skipped.

---

## 2. Assumptions re-checked

### 2a. send-guard: "Stalwart ignores ifInState on EmailSubmission/set" is **false since v1.2.0**  → H4
- `email_submission_set` calls `assert_state(account_id, SyncCollection::EmailSubmission, &request.if_in_state)` before anything else
  (`stalwart/crates/jmap/src/submission/set.rs@v1.2.4:93-101`).
- A mismatch is `trc::JmapEvent::StateMismatch` (`stalwart/crates/jmap/src/changes/state.rs@v1.2.4:68-80`). It goes out as the **method-level** error
  `{"type":"stateMismatch"}` (`stalwart/crates/jmap-proto/src/error/method.rs@v1.2.4:92-97`).
- That covers create, update (cancel) and destroy alike, and nothing is written. CHANGELOG 1.2.0: "`Identity/set` and `EmailSubmission/set` return `oldState`/`newState` and honour `ifInState`".
- The state is the `EmailSubmission` change id (`submission/get.rs@v1.2.4:113-114`), and `newState` is returned (`set.rs@v1.2.4:373-376`).
- Delivery results are written as side values without a change-log entry (`stalwart/crates/email/src/submission/mod.rs@v1.2.4:134-152`), so a delivery
  doesn't bump the state. A mismatch means another submission write, such as another device sending or cancelling.
- What this means for mdmail:
  - Stale comments: `src/jmap.rs:2810-2813`, `src/jmap.rs:2971`, PLAN.md:3479, PLAN.md:3488.
  - **The live test fails as soon as it runs against ≥1.2.0**: `src/reader_live_tests.rs:946-955` expects the stale cancel to be `updated`; it will get
    `["error",{"type":"stateMismatch"}]`. Flip the assertion.
  - The re-check on re-send (`settle_unconfirmed_submission`, `src/jmap.rs:2902`) and `settle_lost_submission` (`src/jmap.rs:3039`) are now
    belt-and-braces on ≥1.2.0. Keep them for older servers and for the lost-answer case (`ifInState` can't tell a landed-but-unanswered submit).
    The 5 s waits could be skipped when a `stateMismatch` was the answer (the server said nothing was written).
  - Normal send: `stateMismatch` is in `definite_write_refusal` (`src/jmap.rs:3613-3614`), so it fails the send with
    "Someone else changed this at the same time; try again." (`src/jmap.rs:3646`). That's safe. Re-reading the state and retrying once (M8) would be better: the server
    guarantees nothing was written. Only a concurrent send from another device triggers it, so Medium/S.
  - Reschedule (`src/jmap.rs:2967-2990`) now gets real `Resubmit::Mismatch` answers. The path exists and is now reachable.
- mdmail's MDN submission (`src/mdn.rs:250`) carries no `ifInState`. Fine.

### 2b. Masked addresses: capability and permission
- `urn:stalwart:jmap` (`Capability::Stalwart`) is offered to **every** token with no permission check (`session.rs@v1.2.4:224-227`). It's then
  - dropped for accounts the user doesn't own (`:68-80`), and
  - dropped when the token is OAuth-scoped without any of `security|settings|full` (`capability_scopes` → `OAuthScopes::STALWART`,
    `session.rs@v1.2.4:263`; `scope.rs@v1.2.4:65`).
- So mdmail's `masked::capability` (`src/masked.rs:51-53`) hides the section only for shared accounts or an OAuth sign-in that lost the Stalwart scopes (the "reduced" path, `src/oauth.rs:200-205`).
- `MaskedEmail` needs `sysMaskedEmail{Get,Create,Update,Destroy,Query}`. These are in the default user role (`permissions.rs@v1.2.4:337-348`) and the OAuth **settings** scope
  (`scope.rs@v1.2.4:514-518`).
- It isn't Enterprise-gated (not in `assert_enterprise_object`, `registry/mod.rs@v1.2.4:24-31`; CHANGELOG 1.1.1).
- Stale in mdmail:
  - `src/masked.rs:7-8` and two other comments ("Stalwart Community among them, have none"): reworded 2026-12-09 (comments only).
  - The Enterprise-message branch in `MErr::unavailable` (`src/masked.rs:44-47`) is now dead.
- Create also accepts `emailPrefix` (1–64 `[a-z0-9_]`, not starting with `_`), `emailDomain` (one of the account's domains), `url` and `expiresAt`
  (`stalwart/crates/jmap/src/registry/mapping/masked_email.rs@v1.2.4:55-131`; `structs.rs@v1.2.4:4454-4470`). mdmail sends only
  `description`, `forDomain` and `enable` (`src/masked.rs:139-144`). See L5.

### 2c. OAuth
- **Public-client registration doesn't persist.** `token_endpoint_auth_method: none` gets a client_id that is the encrypted metadata
  (redirect URIs, scopes, name), and nothing is stored (`stalwart/crates/http/src/auth/oauth/registration.rs@v1.2.4:98-150`).
  - The id is deterministic: the nonce is blake3 of the payload (`stalwart/crates/common/src/auth/oauth/client_id.rs@v1.2.4:23-47`). The same metadata gives the same id, as long as
    mdmail gets port 8791 (`src/oauth.rs:195-197`). With a random fallback port the id changes and consent is shown again.
  - The id stops decoding if the server's `oauth_key` changes, which `src/oauth.rs:160-163` already assumes. Correct.
- **Scope names**: `openid`, `offline_access`, `urn:ietf:params:oauth:scope:{mail,contacts,calendars,files}`,
  `urn:stalwart:oauth:scope:{security,settings,full}` (`stalwart/crates/common/src/auth/oauth/mod.rs@v1.2.4:26-46`). `email`/`profile` are ignored (1.0.2).
  `pick_scope` (`src/oauth.rs:71-80`) is right.
- **What each scope unlocks** (`scope.rs@v1.2.4:237-519`):
  - mail: mail, submission, vacation, sieve, spam samples (get/query/destroy), MailRule, BlockedSender, SafeSender
  - security: AccountPassword, AppPassword, ApiKey, Passkey, OAuthGrant
  - settings: AccountSettings, CalendarSettings, PublicKey, MaskedEmail
  - **ArchivedItem: only `full`** → H2.
  - Token permissions are the role's permissions intersected with the scopes (`stalwart/crates/common/src/auth/access_token.rs@v1.2.4:690-699,873-885`).
- **Refresh**: every refresh rotates (a new `refresh_token` is always returned, `stalwart/crates/http/src/auth/oauth/token.rs@v1.2.4:592-615`).
  - The superseded token is accepted as a retry for 60 s only (`grant.rs@v1.2.4:41,102-125`). Presenting it later revokes the whole grant (1.2.2).
  - mdmail's rotation journal (`src/oauth.rs:415` `Rotation`) is the right shape. Make sure a refresh that fails on the network and is retried after more than 60 s
    with the *old* token can't happen. Worth a live test (L2).
  - Password change and passkey removal revoke grants (1.2.2).

### 2d. Admin
- **Metric names**: see S2 (89/90 ok, M1).
- **Account `quota` vs `quotas`** (`src/admin.rs:215`):
  - `UserAccount` has `quotas: VecMap<StorageQuota,u64>` with keys such as `maxDiskQuota`, `maxEmails`, … (`structs.rs@v1.2.4:7754`; enum `enums.rs@v1.2.4:3516-3538`).
  - `x:Account/get` adds a computed `usedDiskQuota` (`stalwart/crates/jmap/src/registry/get.rs@v1.2.4:376-379`).
  - There's no `quota`, so the column is always empty → M2. Show `usedDiskQuota / quotas.maxDiskQuota`.
- **Enterprise-only objects**:
  - Gated at runtime: `ArchivedItem`, `Metric`, `Trace` (`registry/mod.rs@v1.2.4:24-41`).
  - Compiled only with the enterprise feature: `AiModel, Alert, Enterprise, MessagingGateway, MetricsStore, SpamAi, Tenant, TracingStore`
    (`stalwart/crates/registry/src/schema/properties.rs@v1.2.4:205-388`). Live metrics/tracing tokens also need the edition (`stalwart/crates/http/src/api/mod.rs@v1.2.4:165-200`).
  - mdmail's Admin (`src/admin.rs`) uses none of the compile-gated ones.
- Other Admin calls verified unchanged:
  - Action `@type`s (11/11, `structs.rs@v1.2.4:74-86` vs `src/admin.rs:400-470`).
  - Task `@type`s (20/20).
  - `Task` filter `status:"Failed"` (`stalwart/crates/jmap/src/registry/mapping/task.rs@v1.2.4:535-545`).
  - `QueuedMessage` `recipients`/`returnPath`/`nextRetry`/`size`.
  - `DmarcExternalReport` `from`/`receivedAt`/`report.dateRange*`/`expiresAt`.
  - `ClusterNode`, `IndexQueueStatus`, `Coordinator` singleton.
- `x:Log` sorts by `id` only (`stalwart/crates/jmap/src/registry/mapping/log.rs@v1.2.4:134-140`), so mdmail's `timestamp` sort (`src/admin.rs:231-232`) always takes the fallback (L10).

---

## 3. High and Medium items in detail

**H1 (FIX, High, S): Recover deleted items mislabels and truncates.**
- `src/server_settings.rs:730` queries `limit 500` with the default sort (id descending, so the newest 500; ids are time-ordered), then sorts by `archivedAt` on the client (`:742`).
  The cut is `take(300)` where the rows are drawn (`:904`): past 300 archived items, the older deletions aren't shown. (An earlier version of this note said the query returned the oldest 500; the external review of 2026-12-09 corrected that.)
- Since 1.2.3 the list also holds `CalendarEvent`, `ContactCard`, `FileNode` and `SieveScript` items. They render as "(no subject)" with an empty sender (`src/server_settings.rs:904-909`).
- The empty-state text says "messages" (`:902`).
- Fix:
  - Page the list, or raise the `take(300)` cut. A sort on the query changes nothing.
  - Render per `@type` (title/name/startTime), group or filter by type, and say what restoring each does.
  - This **is** S3. Restore itself already works for every type (`requestRestore`, `:1430`).

**H2 (FIX, High, S): Recover under OAuth is forbidden.**
- `sysArchivedItem*` isn't in any OAuth scope but `full` (`scope.rs@v1.2.4:237-519`; `access_token.rs@v1.2.4:690-699`).
- An OAuth sign-in (security+settings) gets `forbidden` from `x:ArchivedItem/query`, and mdmail shows "You do not have permission…" (`src/server_settings.rs:734`).
- Options:
  - Hide or explain the page when the session is OAuth without `full`; M4 gives the exact answer.
  - Offer an opt-in `full` re-sign-in for this page. A dynamically registered client may request `full` since 1.2.0, but consent is always shown.
  - Point to an app password.
- Tell the owner. Bulwark has the same limit.

**H3 (FIX, High, S–M): managed-script activation fights mdmail's filter script.**
- Since 1.2.0, `VacationResponse/set`, `x:MailRule/set`, `x:BlockedSender/set` and `x:SafeSender/set` all save the server-generated script `managed`.
- When the active script neither *is* `managed` nor `include`s it, saving with anything to run **activates `managed`**, which deactivates the user's script
  (`stalwart/crates/email/src/sieve/rules/managed.rs@v1.2.4:166-188,243-250,341-366`).
- mdmail's generated script includes `managed` only for the vacation case (`src/sieve.rs:605`, `src/vacation.rs:45-49`).
- mdmail's own `SieveScript/set … onSuccessActivateScript` (`src/server_settings.rs:410`) deactivates `managed`, along with any WebUI or Outlook rules and junk lists.
- With vacation off, either side silently switches the other's rules off. The owner can hit this today by using the WebUI 2.x Mail rules or Junk lists, or Outlook rules over EWS.
- Fix: always emit `include :personal :optional "managed";` (first, so junk lists run before mdmail rules) when the server has the `include` extension and a script named `managed` exists or the server is Stalwart ≥1.2. Then every write keeps `Activation::Included`.
- Prerequisite for S5 and for any MailRule work.

**H4 (CHANGE, High, S): send-guard premise.** See §2a. The broken live test makes this High, even though production behaviour is safe.

**M1 (FIX, Medium, S):** `src/dashboard.rs:478,535` `sieve.connection-start` → `manage-sieve.connection-start`.

**M2 (FIX, Medium, S):** `src/admin.rs:215` `x["quota"]` → `usedDiskQuota` / `quotas.maxDiskQuota` (human size; "unlimited" when absent).

**M3 (FIX, Medium, S): signature limit.**
- `src/identities.rs:21-22` caps at 2047 bytes ("Stalwart's Identity/set caps…").
- v1.2.2 made it `maxSignatureSize`, default 102400 (`stalwart/crates/jmap/src/identity/set.rs@v1.2.4:93,322-331`; default
  `stalwart/crates/registry/src/schema/structs_impl.rs@v1.2.4:45150`). It isn't advertised in the session.
- Raise the local cap, for example to 100 KB on Stalwart ≥1.2.2. On `invalidProperties` for `textSignature`/`htmlSignature`, show "the server's limit". Inline-logo signatures then fit.
- The vacation limits (512/2048) are unchanged (`stalwart/crates/jmap/src/vacation/set.rs@v1.2.4:99-110`), so `src/vacation.rs` stays.

**M4 (ADD, Medium, S): use `GET /api/account`.**
- Authenticated; returns `{permissions:[…], edition:"enterprise"|"community"|"oss", locale}`.
- `permissions` is the **effective** list: role ∩ OAuth scopes ∩ the app-password/API-key scope (`stalwart/crates/http/src/api/mod.rs@v1.2.4:123-131`;
  `stalwart/crates/http/src/auth/permissions.rs@v1.2.4:33-125`).
- One call answers H2, the upgraded-server missing permissions for S5/S8 (`sysBlockedSender*`, `sysCalendarSettings*`), and the Enterprise gate. That replaces the
  error-text probes in `src/masked.rs:44-47` and `src/dashboard.rs:739`.

**M5 = S4, M6 = S5, M7 = S6.** See §1.

**M8 (CHANGE, Medium, S):** on a method-level `stateMismatch` from the send's `EmailSubmission/set` (`src/jmap.rs:2817-2829`), re-read the state with
`operation_state` and submit once more before failing. The server guarantees nothing was created.

---

## 4. Low items (ADD / CHANGE / FIX)

| # | Kind | Size | Item |
|---|------|------|------|
| L1 | CHANGE | S | Encryption at rest: since 1.0.2 only `Disabled`/`Enabled{publicKey, headerProtection, encryptOnAppend, allowSpamTraining}` exist (`structs.rs@v1.2.4:3434-3450`). `src/security.rs:455` still offers AES-256/AES-128; the fallback at `:626-635` copes. Drop them on ≥1.0.2 and add `headerProtection` (`None`/`NoConfidentiality`/`Baseline`, RFC 9788; `enums.rs@v1.2.4:1131-1136`). |
| L2 | FIX | S | OAuth refresh: live-test that no path re-presents a superseded refresh token more than 60 s after rotation (`grant.rs@v1.2.4:41,102-125`). That revokes the grant and signs the user out everywhere. |
| L3 | ADD | S | On re-sign-in, revoke the previous grant's refresh token (`src/oauth.rs:517-519` already does this at sign-out) so connected apps doesn't pile up "mdmail" grants (`grant.rs@v1.2.4:290-370`). |
| L4 | ADD | S | `x:AccountSettings` also accepts `locale`, `timeZone`, `description` (`stalwart/crates/jmap/src/registry/mapping/account.rs@v1.2.4:84-100`). Account time zone drives MailRule schedules and Sieve `:zone` (1.2.0). |
| L5 | ADD | S | Masked address create: optional `emailPrefix`, `emailDomain`, `expiresAt`, `url` (`masked_email.rs@v1.2.4:55-131`). |
| L6 | ADD | S | Spam training samples: list/view/delete own `x:SpamTrainingSample` (`structs.rs@v1.2.4:6827`; user role has get/query/destroy, not create, `permissions.rs@v1.2.4:345`; mail scope `scope.rs@v1.2.4:333-336`). |
| L7 | CHANGE | S | Sieve `reject` now sends a failure MDN, not a DSN (1.2.1); Stalwart's own rules use `ereject`. mdmail emits `reject` (`src/sieve.rs:399`, offered by `:415`). Prefer `ereject` when listed (`stalwart/crates/sieve/src/compiler/grammar/mod.rs@v1.2.4:907`). |
| L8 | ADD | S | Send from sub-addresses (`jane+shop@`) with `mustMatchSender` (1.2.3): identity picker could allow `+tag`. |
| L9 | FIX | S | Dashboard/Admin on Community: map `forbidden` + "Enterprise edition" text (or M4 `edition`) to the Enterprise message (`src/dashboard.rs:739`). |
| L10 | CHANGE | S | Admin Logs: sort `id` descending (only supported sort, `log.rs@v1.2.4:134-140`); use the new filters `level`, `event` (exact or family), `timestamp` window, `text` (`log.rs@v1.2.4:86-122`; 1.2.2). Paging only by `anchor`, not `position` (`:142-146`). |
| L11 | ADD | S | Archived item "keep until": `archivedUntil` can be extended (`archived_item.rs@v1.2.4:69-79,105-130`). |
| L12 | ADD | M | Admin: DMARC internal, TLS and ARF reports (`DmarcInternalReport`, `TlsExternalReport`, `TlsInternalReport`, `ArfExternalReport`), trace search by account (Enterprise, 1.2.2), queue retry. |
| L13 | ADD | M | S8 working hours (`x:CalendarSettings`). |
| L14 | ADD | L | S8 `x:MailRule` (design choice; removes H3 at the root and shares rules with Outlook/EWS). |
| L15 | ADD | S | S7 Range/ETag resume. |
| L16 | FIX | S | Dead fallbacks/comments: `src/server_settings.rs:731-733` (unsupportedFilter path), `src/masked.rs:7-8,44-47`, `src/mdn.rs:1-4`. |

Not relevant for mdmail (checked):
- Exchange/EWS/MAPI/ActiveSync
- Branding/alerts/messaging gateways (admin, 1.2.4)
- FoundationDB, backups, mirrored blob store
- DKIM/DNS
- IMAP fixes
- WebSocket/EventSource fixes: mdmail uses EventSource (`src/jmap.rs:3154`). Sessions now end on token revocation or a permission/password change (1.2.0), and the existing reconnect covers it.
- `Quota/get` "only for capabilities in `using`" (1.2.3): mdmail sends all session caps (`src/jmap.rs:798`). Fine.
- 1.0.1 "`/set` returns only the id" for Mailbox/AddressBook/ContactCard/Identity: mdmail reads only `created.*.id` (grep found no other created properties read).
- `CalendarEvent/set` refuses non-IANA zones (1.2.0): mdmail uses `iana_time_zone` (`src/platform/mod.rs:26-27`). Fine.
- Junk training via `$junk`/`$notjunk` keywords works as before (`src/mail.rs:2751-2752`; `stalwart/crates/jmap/src/email/set.rs@v1.2.4:1463-1480`).

## 5. Suggested ROADMAP edits
- S2 → "fix `sieve.connection-start` (dashboard.rs:478,535); other 89 ids verified".
- S3 → fold into H1 (rendering + sort), with H2 noted.
- S5 → "after H3 (always include `managed`)".
- New: H3, H4 (update the live test and comments, PLAN.md:3479/3488), M2, M3, M4.
