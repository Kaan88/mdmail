# Sync between devices

Enable **Sync between devices** in **Settings → Backup & reset**. mdmail uses the first saved login by default. Choose **Sync account** to use another account’s personal Files. Devices should choose the same Stalwart account. Each signs in separately. An account selected for sync can stay connected in the background while you read another account’s mail.

**This device only** pauses sending and receiving the selected section on that installation. The other devices keep their copy. Turning off the main switch pauses all sections. The device list shows the last time each installation checked in. mdmail records a check-in with local changes and at most once per 15 minutes for a pull alone, to avoid triggering an endless exchange of status updates.

An upgrade keeps the existing Inbox settings sync until the first successful Files sync. mdmail sends pending Inbox edits before importing. If a pending write fails, migration waits for a successful retry so the older Inbox copy cannot overwrite the edit. If Inbox sync was already off, mdmail skips the Inbox and gives pending local edits priority in Files. After migration, turning off Files sync pauses syncing on that device.

## Data and account scope

| Section | Data |
| --- | --- |
| Preferences | Known mdmail settings, including display, reading, composing, desktop behavior, accessibility, external content, and confirmation choices. |
| Mail and Files | Pins, notification mutes, Do Not Disturb, trusted senders, folder appearance, keywords, identity preferences, Files view preferences and favorites, saved searches. |
| Calendar | View mode, display preferences and shared calendar colors. |
| Assistant providers and preferences | Providers, endpoints, models, prompts, and assistant behavior. |
| Assistant chat and memory | Per-account notes and saved chat transcripts. Chats finished while sync is enabled appear under **Assistant → Chat history**. The archive contains user-visible text without tool state, approvals or live Claude sessions. |
| Search and compose | Per-account recent searches and learned compose-style statistics. |
| MCP server list | Profile `mcp.json` entries under `mcpServers` with type, enabled state, description and an HTTP(S) URL without embedded credentials, query or fragment. Commands, arguments, environment and headers are local. The temporary Claude bridge configuration is separate. |
| AI API keys | OpenAI-compatible and Anthropic key entries and each key’s bound provider origin, encrypted as described below. |

Use **Sync now** after editing the profile’s `mcp.json` outside mdmail.

An MCP URL with local credentials stays on its device. If a synced URL changes scheme, host or port, mdmail clears the previous endpoint’s local headers.

Start at login, OS handler registrations, window and pane geometry, local CLI paths, command approvals, caches, recent Files activity, recovery drafts, account credentials and administrative keys are device-local. The profile’s login IDs are local as well. Per-account data uses a hash of the canonical server and authenticated principal to find the matching login on another install. Accounts present on only one device can keep their data in the shared document until a matching login is available on another device.

## Passphrase and security

The first device can set a passphrase of at least 12 characters. Enter it once on each additional device. The passphrase goes into the profile’s Windows Credential Manager, macOS Keychain, or Linux Secret Service. A device without a working passphrase continues to sync the other sections and reports the cloud API keys as locked. Separately configured local keys can still be used. A key keeps its original provider-origin binding even when a remote edit changes the provider URL.

To rotate the passphrase, unlock the old envelope on the device first, then use **Change passphrase** and enter the replacement. Other devices can unlock with the new passphrase. The current passphrase is necessary to recover synced keys from an existing envelope. Rotation re-encrypts the current file and cannot revoke a key already copied into another installation’s OS vault.

All other synced content is readable by the account owner and the Stalwart server. The storage path is `.mdmail-sync.json` at the root of the selected account’s personal Files. mdmail hides this file from Files listings even when hidden files are shown. It requires the modern FileNode capability and writable personal storage, and refuses a shared sync node. Stalwart 1.0 introduced the server-side root creation restriction for delegated accounts that this design relies on. Stalwart 1.2 returns ACLs on directories. The root file has no directory ACL to inherit. [Stalwart File Storage](https://stalw.art/docs/collaboration/file-storage/) · [FileNode implementation](https://github.com/stalwartlabs/stalwart/blob/v1.2.3/crates/jmap/src/file/get.rs)

## Document format and merge

The UTF-8 JSON file has `format: 1`, `items`, `devices`, and an optional `keys` envelope. `items` maps a section and preference or data source to its item records. An item record contains `stamp: [utcMilliseconds, deviceId]` and, when live, `value`. The greater stamp wins. Equal timestamps use the installation ID. The first import uses the minimum stamp so an established remote value wins. Arrays with identity, such as chats, search history, trust lists and pins, are joined by item identity. A deleted item retains its stamp without `value`, so an older client cannot restore it by coming back online. The file compacts each item to one current record. It retains tombstones while older installations may still reconnect and stops with a visible error if the document exceeds 4 MiB.

The `keys` envelope contains unpadded standard Base64 `salt`, `nonce` and `ciphertext` fields. Argon2id v1.3 derives a 32-byte key with 64 MiB of memory, three iterations, one lane and a fresh random 16-byte salt. AES-256-GCM uses a fresh random 12-byte nonce and the associated data `mdmail device sync v1: API keys`. The ciphertext includes the authentication tag. Its plaintext is a map of per-provider records with the same stamp and tombstone rules. A device that cannot unlock the envelope preserves it during other updates.

mdmail reads the node and its FileNode state before downloading the blob. A replacement uploads a blob, then commits a guarded `FileNode/set` using `ifInState`. Initial creation rejects name collisions. On a conflict the client rereads and merges. FileNode push and stream reconnect trigger pulls, and local edits are debounced. There is no periodic full-file polling. Once a current Files document exists, mdmail uses that document instead of writing to Inbox metadata. On the first creation only, it can seed the new document from the validated `org.barbican.settings` Inbox metadata. The old metadata is left in place for older builds.

When Inbox settings are enabled, mdmail tries to send pending Inbox changes before migration. If that fails, it carries those changes directly into Files, where they take precedence over conflicting values. It still imports a readable Inbox copy when creating the Files document. Migration warnings appear in **Device sync status → View details** and are recorded in `device-sync-migration.log` in the local profile.

Legacy Inbox writes use JSON objects for the manifest and each part, as required by JMAP Object Metadata. Each part holds its text in a `d` field. Updated clients can still read older string parts. Older builds cannot read the object-wrapped parts written by updated clients.

AI connections merge by connection: `assistant/connectionItems` holds one record per connection (keyed by the digest of its id), with a tombstone for a removed one, so edits of different connections on two devices both survive and the later of two edits (or of an edit and a removal) of one connection wins. For builds before it, `assistant/connections` still holds the whole list, always written from the merged records and stamped with the newest one. A list newer than every record was written by such a build; it is diffed connection by connection against the records it replaced. Such a list never restores a removed connection, so an older build's edit of a connection that a newer build removed earlier is dropped: it cannot be told apart from a stale list. A connection such a list lacks is removed (it may be stale) without deleting that connection's API key. A document without records is seeded from the list. A connection's synced API key follows it: the key of a removed connection is deleted and its removal synced, and a removal that loses to a later edit does not take the key with it.

Search history keeps the ten newest synced revisions in the same order on every device. A query moved to the front by a repeat search gets a newer revision. First import seeds missing queries in their existing local order. Evicted revisions become tombstones, and a new search can add the same query again.

## Tests

Run `cargo test --locked` for the merge, encryption, and data-boundary tests. The ignored `live_device_sync_guard_and_push` test uses the same `MDMAIL_TEST_STALWART_PORT` and `MDMAIL_TEST_ALICE_PASSWORD` settings as the existing Files integration tests. Point it at a disposable Stalwart 1.x on loopback with the `alice@barbican.test` fixture, then run `cargo test --locked live_device_sync_guard_and_push -- --ignored`. It creates a uniquely named test file, watches FileNode push, races two independent sessions against one state, retries the losing edit, and removes the fixture.

Run `cargo test --locked live_inbox_metadata_object_parts_round_trip -- --ignored` against the same disposable fixture with an empty Inbox settings namespace. It checks Stalwart's rejection of old string parts, the object-encoded write and read, and namespace cleanup.
