# Upgrades and on-disk formats

These rules have applied since 1.0. Round Robin edition only.

## Which upgrades are supported

- **Any edition release from `0.6.0-rr.1-beta.1` onward to the current build**, on Android and
  macOS, in one step. Skipping releases is fine: each build reads every older format in the table
  below.
- **Channel switches (Stable, Beta, Nightly).** All channels are the same app (`in.roundrobin.bridgey`)
  with the same storage; a switch only changes which feeds the updater reads. Moving to a more
  stable channel never installs an older build: the app waits until that channel has a build newer
  than the installed one (see [rr-edition.md](rr-edition.md)). So a channel switch is always an
  ordinary upgrade.
- **Not covered:** upstream Bridgey (`dev.bridgey.android`, `dev.bridgey.mac`) is a different app;
  the edition never reads its data, and moving between them means pairing again. The test build
  `v0.6.0-rc.2-rr.1` still used the upstream ids, so it is upstream for this purpose. Local builds
  (`<next>-dev`, build 1) are for development and carry no promise.

## Downgrades

Downgrades are not supported. Here is what happens if you try:

- **Android:** Android refuses to install a build with a lower version code over a newer one. The
  only way back is to uninstall, which deletes everything the app keeps, including its Keystore
  identity key. Every Mac then has to forget the phone and pair again.
- **macOS:** nothing stops you from opening an older DMG. An older build then reads the newer files
  like this:
  - **Back to Beta 7 or earlier (from Beta 8 or later): pairing is lost in that build.** Those builds
    read the Keychain, which after the move holds only the marker `moved-to-trust-v3.json` (or
    nothing). They see no trusted phones and create a new identity key, so phones must pair again.
    `trust-v3.json` stays where it is; upgrading again uses it, so the pairing from before the
    downgrade comes back, and pairings made while downgraded are lost.
  - Activity stream: an older build drops item kinds it does not know (folders before Beta 10,
    clipboard offers before Beta 5) and fields it does not know; its next write removes them. Before
    Beta 4 the file is not read at all.
  - Settings: an older build ignores keys it does not know. They stay in the app's defaults and are
    used again after the next upgrade.
  - Folder journals (before Beta 10), the remote control audit (before Beta 9) and the code model
    files (before Beta 13) are ignored and left on disk.
  - Codes from messages: since this rule, an engine value a build does not know reads as "On
    this Mac", never as the cloud.

If you must go back, the reliable path is: Forget the device on both sides, install the older
build, pair again.

## What an upgrade preserves

| What | Kept on upgrade | Limits that still apply |
| --- | --- | --- |
| Pairing: this device's identity key and the devices it trusts | Always | None |
| This device's id (`deviceID`, `device_id`) | Always | None |
| Settings on both apps | Always; a setting added later starts at its default | None |
| Activity stream | Every item | 200 items, 7 days |
| Notification history (Mac, optional) | Every item | 200 items, 7 days |
| Notification history (phone, optional) | Every item | 5,000 items, 8 MB, 7 days |
| Remote control audit (Mac) | Every entry | 500 entries, 30 days |
| Mac actions log (Mac) | Every entry | 500 entries, 30 days |
| Each Mac's saved list of Mac actions (phone) | Every list | Replaced by the Mac's next list |
| Reconnect address book | Every record | 4 addresses per device |
| Folder transfer journals (both directions, downloads and uploads) | Resumable transfers | 24 hours after the last progress |
| Tray (Mac) | Every item; files and folders are bookmarks, so they must still exist | 200 items |
| Transfer history (Mac) | Every entry | 2,000 entries, 30 days |
| Clipboard cache | Items still in date | 24 hours, 2 GB |
| Clipboard history (phone) | Every item still in date, and every pinned item | 7 days, 500 items, 200 MB; pinned items stay |
| Email accounts watched for codes (Mac) | Every account and its password | 10 accounts; on another Mac the passwords have to be typed again |
| On-device code model, its paused download and the terms acceptance (Mac) | Always | None |
| The person's own list of devices, its box key and shared settings (accounts, Continue with Tailscale) | Always. A version this build cannot read is kept and nothing starts again in its place | None |

Not covered: the diagnostics logs (`diagnostics.json` on both, a bounded ring that may be reset),
the update download cache, and Sparkle's own state. Connection health, the Mac's battery alert memory
(which alerts were shown this charge cycle) and the phone's record of the Do Not Disturb that Focus sync
turned on are kept in memory only and start again with the app.

## How formats are versioned

- **Explicit versions** where a format may need a hard break: `trust-v3.json` (`"version": 3`),
  the old Keychain accounts (`trusted-devices-v1`, `p256-signing-v1`, `state-v2`), the Android
  Keystore alias `bridgey.identity.p256.v1`, folder journals (`"version": 1` on the Mac, header
  `v1` on Android), clipboard offers (`"version": 1`), the address book keys (`address_book_v1`,
  `reconnect.addressBook.v1`) and the code model manifest (`"schema": 1`).
- **Additive JSON** for history files (activity stream, notification history, remote control
  audit): no version field. Fields and kinds are only ever added; readers ignore what they do not
  know and give a missing field its default.
- **Preferences** (Android SharedPreferences, macOS UserDefaults): one key per setting. A new
  setting gets a new key and a default. A key is never renamed, never reused and never changes its
  type (on Android a type change makes the read throw). A retired setting's key is simply no longer
  read.
- **When a reader meets a version it does not know:** the pairing file is refused, left untouched
  and pairing waits (the panel says so); it is never overwritten and never replaced by a new
  identity. Folder journals and clipboard offers of an unknown version are dropped, because they
  only hold work in progress.

## Rule: every format change has a fixture and a test

Any change to what the apps write to disk (a new file, field, key or stored enum value, a renamed
file or folder, a changed type or encoding) needs, in the same change:

1. A **fixture** of the format as released builds wrote it, in
   `protocol/test-vectors/migrations/android/` or `protocol/test-vectors/migrations/macos/`.
   Synthetic only: throwaway keys, made-up names and ids, no real data. Fixtures of released
   formats are never edited; add a new one next to them.
2. A **test** in the migration suite proving the current build loads every older fixture without
   losing trust, settings or history, and drops malformed or unknown entries without crashing:
   `android/app/src/test/java/dev/bridgey/android/migrations/` (JUnit 4 and Robolectric) and
   `macos/Tests/BridgeyMacTests/Migration*Tests.swift`.
3. A new row in the table below.

Readers should drop a bad entry on its own rather than the whole file, and trust must never fall
back to a new identity because a read failed.

Run the suites:

```sh
# Android
cd android && ./gradlew :app:testDebugUnitTest --tests 'dev.bridgey.android.migrations.*'

# macOS
cd macos && swift test -Xswiftc -warnings-as-errors --filter Migration
```

The tests use temporary folders and an injected Keychain reader (`LegacyKeychainSource`); they never
touch the real Keychain or the user's Application Support. `BridgeySettings` on the Mac reads
`UserDefaults.standard`, which under `swift test` is the test runner's own domain; the test saves
and restores every `settings.*` key there.

## Formats

"Beta N" is the first edition tag `v0.6.0-rr.1-beta.N` that contains them.

### macOS

| Store | Where | Shape | Introduced | Fixture |
| --- | --- | --- | --- | --- |
| Pairing state, Keychain (v1) | Keychain `in.roundrobin.bridgey.trust` / `trusted-devices-v1` and `in.roundrobin.bridgey.identity` / `p256-signing-v1` | Trust: JSON map, device id to `{id, name, identityKey}`. Identity: the raw 32-byte P-256 key | Beta 1 (696a99d), last written by Beta 7; moved to the file once, then retired with the marker | `trust/keychain-beta.1/` |
| Pairing state, Keychain (v2) | Keychain `in.roundrobin.bridgey.trust` / `state-v2` | JSON `{identityKey (base64), devices: {id: {id, name, identityKey}}}` | Branch builds only (dbb157e), never in a tag | `trust/keychain-branch/` |
| Pairing state, file (v3) | `~/Library/Application Support/in.roundrobin.bridgey/trust-v3.json` (0600, folder 0700, no backup) | `{version: 3, identityKey: base64 raw key, devices: [{id, name, identityKey}]}`, sorted keys, devices by id | Beta 8 (c23ae57) | `trust/trust-v3.*.json` |
| | | Adds `guests`: the devices paired for a while, as `devices` with `guest`, `expiresAt`, `ownEndsAt`, `peerEndsAt` and `guestSeenAt` (Unix ms). Missing reads as none, and everything in `devices` is permanent. An older build skips the list, so going back never makes a guest permanent | 1.2 | `trust/trust-v3.guest.json` |
| | | Adds `listed`: devices only the person's signed list vouches for, as `devices` with `account` and `listed` (both true). Missing reads as none. An older build skips the list, because it could not hear that one was removed; the list makes them again. `account` may also stand on a record in `devices`: that device is on the list too | 1.2 | `trust/trust-v3.listed.json` |
| Pre-Keychain trust | defaults `trustedDeviceIDs`, `trusted.<id>.name`, `trusted.<id>.identityKey` | Strings | Upstream before 0.2 only; the edition never wrote it but still imports it | (MacTrustRegistryTests) |
| Device id | defaults `deviceID` | Lower-case UUID | Upstream; Beta 1 | `settings/defaults.beta.*.plist` |
| Settings | defaults `settings.*` | Beta 1: `deviceName`, `onboarding.completed`, `notificationHistory.enabled`, `receiveFolderPath`, `receiveFolderBookmark`, `global.<feature>`, `device.<id>.<feature>` | Beta 1 (upstream keys) | `settings/defaults.beta.1.plist` |
| | | `activity.previews`, `reduceMotion`, `autoClipboard.enabled`, `autoClipboard.device.<id>` | Beta 4 (5fe35fc, d1be408) | `defaults.beta.4.plist` |
| | | `clipboardFiles.enabled`, `clipboardFiles.eagerLimit` (number) | Beta 5 (e19c4bf) | `defaults.beta.5.plist` |
| | | Feature `remote_input_draft1` in `global.*` and `device.*` (off by default) | Beta 9 (01396c0) | `defaults.beta.9.plist` |
| | | `folders.includeHidden`, `folders.includeSystem`; also `folders.lastDestination.<id>` (`{placeId, path}`) | Beta 10 (4e97e06) | `defaults.beta.10.plist` |
| | | `calls.ring`, `logging.*` (9 switches) | Beta 11 (ed3b49c, 1c83719) | `defaults.beta.11.plist` |
| | | `codes.enabled`, `codes.autoCopy`, `codes.installId`, `codes.engine`, `codes.model.acceptance` (JSON data, ISO 8601 dates) | Beta 13 (9e23012, d2c9129) | `defaults.beta.13.plist`, `defaults.codes-before-engine.plist` |
| | | `folders.receiveMode` (`fixed`, `ask`), `folders.conflict` (`ask`, `merge`, `replace`, `new_folder`), `files.tagReceived` | 0.8.0-rr.1 (3118376) | `defaults.0.8.0-rr.1.plist`, `defaults.files2-wrong-values.plist` |
| | | v0.9 automation: feature `mac_actions_draft1` in `global.*` and `device.*` (off by default, granted per phone); `links.openRightAway`; `batteryAlerts.<id>.low` and `.full` (integers; a value outside the choices reads as the default); `focusSync` (JSON data `{share, follow, onShortcut?, offShortcut?}`); `camera.copyToClipboard` | Merged after 0.8.0-rr.1-beta.1 (2600a48, b34a5cd, ffe8b8b, 85ef25f) | `settings/defaults.automation.plist` |
| | | `calls.otherApps` (`ask`, `call_now`, `refuse`; a value this build does not know reads as `ask`) | 0.10.0-rr.1 | (absent from every older snapshot, so it reads as `ask`; `MigrationSettingsTests`) |
| Mac actions list | defaults data `settings.macActions.config` | JSON `{switches: [name, Bool, ...] (lock, sleep, screensaver, volume), apps: [{bundleID, name}], shortcuts: [{id (lowercase UUID handle), name}]}`; a switch this build does not know, or an app or Shortcut that does not decode, is dropped on its own | Merged after 0.8.0-rr.1-beta.1 (2600a48) | `settings/defaults.automation.plist` |
| Send and drop options | defaults `send.lastDevice`, `send.menuBarDrop` (`spring_open`, `tray`, `instant`), `send.optimization.v1` (JSON data `{imageMode, maxEdge, format, quality, stripLocation, stripCamera, stripDates, videoMode, folderMode}`) | Strings and data; unknown values read as the defaults | 0.8.0-rr.1 (c29f0fe) | `settings/defaults.0.8.0-rr.1.plist` |
| Phone files window | defaults `phoneFiles.last.phone`, `phoneFiles.last.section`, `phoneFiles.sort`, `phoneFiles.sort.descending`, `phoneFiles.last.place.<id>`, `phoneFiles.last.path.<id>` | Strings and a Bool | 0.8.0-rr.1 (5894544) | `settings/defaults.0.8.0-rr.1.plist` |
| Other defaults | `updates.channel`; `media.player`, `media.pauseForCalls`, `shortcuts.*` | Strings and Bools | Beta 1 (696a99d); media and shortcuts upstream | `settings/defaults.beta.*.plist` |
| Reconnect address book | defaults data `reconnect.addressBook.v1` | JSON `{id: {addresses: [{host, port, source, lastSeen}], lastConnectedAt?}}`, dates in seconds since 2001 | Beta 8 (c4d5b6e) | `reconnect/` |
| Activity stream | `.../in.roundrobin.bridgey/activity-stream.json` (0600) | Array of `{id, kind, deviceID?, deviceName, fileName?, preview?, appName?, sensitive, automatic, count, at}`, dates in ms | Beta 4 (5fe35fc) | `activity/activity-stream.beta.4.json` |
| | | Adds `bytes?`, `content?` and the `clip_offer_*`, `clip_paste*` kinds | Beta 5 (e19c4bf) | `activity-stream.beta.5.json` |
| | | Adds `fileCount?`, `destination?`, the `folder_*` kinds and folder facts in `content` | Beta 10 (4e97e06) | `activity-stream.beta.10.json` |
| Notification history | `.../in.roundrobin.bridgey/notification-history.json` (0600) | Array of `{id, packageName, applicationName, title, text, receivedAt}`, dates in seconds since 2001 | Upstream (84d1b54); edition folder since Beta 1 (696a99d) | `notification-history/` |
| Remote control audit | `.../in.roundrobin.bridgey/remote-control-audit.json` (0600) | Array of `{id, deviceID, deviceName, mode?, accepted, startedAt, endedAt, endReason, counts, dropped, rejected}`, sorted keys, dates in ms | Beta 9 (01396c0) | `remote-control/` |
| Mac actions log | `.../in.roundrobin.bridgey/mac-actions-audit.json` (0600, folder 0700) | Array of `{id, deviceID, deviceName, action, title, outcome, at}`, sorted keys, dates in ms; 500 entries, 30 days; an entry that does not decode is dropped on its own | Merged after 0.8.0-rr.1-beta.1 (2600a48) | `mac-actions/` |
| Folder journals (sender) | `.../in.roundrobin.bridgey/FolderTransfers/<id>.json` (0600, folder 0700) | `{version: 1, folderTransferId, deviceID, deviceName, rootPath, bookmark?, displayName, rootName, options, destination?, destinationLabel?, manifestSha256, fileCount, totalSize, createdAt, lastProgressAt, completed}`, dates in ms | Beta 10 (c4c49fb) | `folder-transfers/` |
| | | Adds `roots?` and `into?` (uploads into a phone folder) | 0.8.0-rr.1 (60898ae) | `folder-transfers-0.8/` |
| | | `<id>.entries` beside it (0600): array of `{path, size?, sha256?, modified?, source}`, the accepted manifest; without it the folder is scanned again | 1.2 | `FolderResumeTests` |
| Folder journals (receiver) | `.../in.roundrobin.bridgey/FolderReceives/<id>.journal` (0600, folder 0700) | Text: `v1 <base64 JSON header {version, folderTransferId, peerID, peerName, manifestSha256, createdAt, directoryPath, rootPath, rootName, choice, into, downloadRequestId?, purpose?, destinationLabel, topNames, fileCount, totalSize, displayName}>`, then `d`, `p` (percent-encoded paths), `f`, `x` lines; last progress is the later of the file's modification time and `createdAt`. A journal this build cannot read is removed | 0.8.0-rr.1 (60898ae) | `folder-receives/` |
| | | Adds `layoutSha256?` to the header and `k <entry> <path> <size> <sha256> <length> <prefixSha256>` lines (a part file that can go on); 1.1 ignores both | 1.2 | `folder-receives-1.2/` |
| Tray | `.../in.roundrobin.bridgey/Tray/tray.json` (0600) and `Tray/Items/<id>/<name>` (dropped images) | Array of `{id, kind (file, folder, data, text, link), name, size, addedAt, bookmark?, path?, storedName?, text?}`, dates in ms; at most 200; an item that does not decode is dropped on its own | 0.8.0-rr.1 (a7bbb71) | `tray/` |
| Transfer history | `.../in.roundrobin.bridgey/transfer-history.json` (0600, folder 0700) | Array of `{id, date, direction (sent, received), deviceID, deviceName, name, isFolder, fileCount, bytes, outcome (completed, incomplete, failed, cancelled), localPath?, destination?, download}`, dates in ms; 2,000 entries, 30 days; an entry that does not decode is dropped on its own | 0.8.0-rr.1 (3118376) | `transfer-history/` |
| | | Adds `waited?` (waited 24 hours for a device that stayed away) and `upload?` (an upload into a Phone files folder), Booleans; missing in older entries. Also `unsure?` (it ended while the device was saving it) | 1.1 | read as optional |
| Waiting sends | `.../in.roundrobin.bridgey/waiting-sends.json` (0600, folder 0700); no file when nothing waits | Array of `{id, group, deviceID, deviceName, kind (file, folder, text), name, size, addedAt, bookmark?, path?, text?, optimization?, stage? (sending, confirming), transferID?, starts?}`, dates in ms; 24 hours; `stage` only while a file or folder is being sent, read back at the next launch; an item that does not decode is dropped on its own | 1.1 | `WaitingSendsTests` |
| | | Adds `stoppedID?` (the transfer it was before it was cut off); sends to a connected device are listed too | 1.2 | `WaitingSendsTests` |
| Late cancels | `.../in.roundrobin.bridgey/late-cancels.json` (0600); no file when empty | Transfer IDs cancelled here while their device was away, with the device, whether it is a folder, and the time; 24 hours, at most 200 | 1.2 | `FolderResumeTests` |
| Phone files caches | `~/Library/Caches/in.roundrobin.bridgey/PhoneFiles/` (thumbnails named by SHA-256, `listings/`, `originals/`) and `SendOptimized/` (optimised copies by content hash) | Rebuildable caches, no fixture | 0.8.0-rr.1 (5894544, 7a81a0c) | names pinned in `MigrationFiles2Tests` |
| Clipboard cache | `.../in.roundrobin.bridgey/ClipboardCache/<offerId>/<index>/<name>`, `.handed-out`, `outgoing/` | Folders and files only, no index file | Beta 5 (e19c4bf) | built in the test |
| Code model | `.../in.roundrobin.bridgey/Models/installed.json`, `download.json`, `bridgey-otp-v<N>.gguf(.part)` | `installed.json`: `{version, name, size, sha256, fileName, installedAt}`; `download.json`: `{manifest, userPaused}`; ISO 8601 dates | Beta 13 (d2c9129) | `models/` |
| Email accounts watched for codes | `.../in.roundrobin.bridgey/mail-accounts-v1.json` (0600, folder 0700, no backup, never synced); no file without accounts | `{version: 1, key?: base64 Secure Enclave blob, accounts: [{account: {id, provider, user, host, port, paused}, sealed? or secret?}]}`; `sealed` is `<base64 one-time public key>.<base64 ChaChaPoly box>`, `secret` only on a Mac without a Secure Enclave. An entry that does not decode is dropped on its own; a file that cannot be read reads as no accounts | 1.2 | `mail-accounts/mail-accounts-v1.json` |
| Account and Tailscale list | `.../in.roundrobin.bridgey/account-v1.json` (0600, folder 0700, no backup, never synced); no file until one is turned on | `{version: 1, record: {state?, email?, google, revision?, onlyHere, removals, notices, wentBackAt?, signedInAt?, replacesBox, remindedAt?}, key?: base64 Secure Enclave blob, sealed? or tokens?}`. `state` is the shared code's own text; `removals` holds the ID of each removal carried out here; `sealed` as for email accounts, `tokens` only on a Mac without a Secure Enclave. A missing field has its default and an unknown notice is dropped. A file that cannot be read is kept and nothing starts again in its place | 1.2 | built in the test (`AccountTests`) |
| Screen grants (which phones may see this Mac) | `.../in.roundrobin.bridgey/screen-grants-v1.json` (0600, folder 0700, no backup, never synced) | `{version: 1, grants: {id: {mode (ask, always), key (hex SHA-256 of the identity key)}}}`, sorted keys; Off was stored by removing the entry | 1.0 Beta 5 (2b43d450) | `screen-grants/screen-grants.1.0.0-beta.5.json` |
| | | Adds `unattended` (Unattended access, a Boolean; missing reads as on) and `off` entries (an explicit Off); a device without an entry, or with one for another key, is Default. An entry that does not decode is Off for that device whatever its key; a file that cannot be read turns the switch off and keeps every device ID it still names as Off; `unattended` null reads as off | Unattended access (26 Nov) | `screen-grants/screen-grants.bad-entries.json` |

### Android

| Store | Where | Shape | Introduced | Fixture |
| --- | --- | --- | --- | --- |
| Identity key | Android Keystore alias `bridgey.identity.p256.v1` | EC P-256 signing key, never leaves the Keystore | Upstream 0.1 (fd97fd1), unchanged | name pinned in `StorageNamesTest` |
| Trusted Macs | SharedPreferences `bridgey.trust` | `peer.<id>.name`, `peer.<id>.identityKey` (base64 public key); a key without a name shows as "Unknown device" | Upstream 0.1 (fd97fd1), unchanged | `shared_prefs/beta.*/bridgey.trust.xml` |
| | | Adds `peer.<id>.guest` (Boolean) and the longs `expiresAt`, `ownEndsAt`, `peerEndsAt`, `guestSeenAt` for a device paired for a while; without `guest` the device is permanent, and a guest without `expiresAt` is deleted at start | 1.2 | `shared_prefs/guest/bridgey.trust.xml` |
| Device id and service switch | SharedPreferences `bridgey` | `device_id` (UUID), `bridgey_enabled` | Upstream | `bridgey.xml` |
| Onboarding | SharedPreferences `bridgey_onboarding` | `completed` | Upstream | `bridgey_onboarding.xml` |
| Settings | SharedPreferences `bridgey.settings` | `device_name`, `global.<feature>`, `device.<id>.<feature>`, `notification.application.<package>`, `notification.disabled_packages` (string set), `calls.direct_enabled` | Beta 1 (upstream keys) | `shared_prefs/beta.1/` |
| | | `clipboard.auto.global`, `clipboard.auto.device.<id>`, `clipboard.background.enabled` | Beta 4 (c3edc84) | `beta.4/` |
| | | `clipboard.files.enabled`, `clipboard.files.eager_limit` (long) | Beta 5 (0982ca4) | `beta.5/` |
| | | `connection.keep_wifi_awake` | Beta 8 (129147d) | `beta.8/` |
| | | Feature `remote_input_draft1` (off by default) | Beta 9 (24a55f7) | `beta.9/` |
| | | `files.folder_destination`, `files.folder_conflict`, `files.folder_default_place`, `files.folder_allow_replace`, `files.folder_recent` (JSON) | Beta 10 (af501f7) | `beta.10/` |
| | | `clipboard.screenshot.enabled`, `logging.*` (9 switches) | Beta 11 (3ba3f65, 1c83719) | `beta.11/`, `beta.13/`. `clipboard.screenshot.enabled` is not read since 27 December 2026 |
| | | `files.allow_browse` (on by default; "Allow other devices to change files here" keeps `files.folder_allow_replace`) | 0.8.0-rr.1 (3118376) | `shared_prefs/0.8.0-rr.1/` |
| | | `files.folder_include_hidden`, `files.folder_include_system` (both off by default, as the Mac's `folders.includeHidden` and `folders.includeSystem`) | 0.10.0-rr.1 | Not read since 27 December 2026, like `files.folder_conflict`, `notifications.smart_routing`, `calls.quiet.mode` and `calls.quiet.restoration`: the phone fixed these |
| | | v0.9 automation: features `mac_actions_draft1` and `camera_draft1` in `global.*` and `device.*` (both on by default), `focus.share`, `focus.follow` | Merged after 0.8.0-rr.1-beta.1 (8c62f61, 08b2a15, bb5f5ca) | `shared_prefs/automation/` |
| | | `screen.on_by_sync` (Boolean): Share screen with other devices was turned on by settings sync, not on the phone, so it allows no unattended viewing; missing reads as off (a choice made on the phone) | Unattended access (26 Nov) | (absent from every older snapshot; `ScreenSharingSettingsTest`) |
| | | `codes.on_phone` (Boolean, off by default; missing reads as off): Show codes on this phone. `codes.cloud_when_no_mac` (Boolean, older) now follows it while missing; `codes.cloud_settled` marks that an install with codes already on and no choice got it stored as off | 1.2 | (absent from every older snapshot; `CloudCodesSettingTest`) |
| Settings sync | SharedPreferences `bridgey.sync` | Adds `notes` (JSON `{since, origins, settled}`) and `list.seen` (JSON). Without `notes`, the first start writes `since` as now, so differences from before stay until someone settles them. `excluded` (key names) is unchanged and now means Only on this phone. The Mac's `settings.sync.notes`, `settings.sync.list.seen` and `settings.sync.excluded` are the same | 1.2 | (absent from every older version) |
| Appearance and privacy | SharedPreferences `bridgey.ui` | `show_activity_previews`, `reduce_motion` (Beta 2, 6030623 and a992670); `qs_tile_added` (Beta 4, deac2c5); `battery_prompt_shown` (Beta 8, 129147d) | Beta 2 | `bridgey.ui.xml` |
| Updates | SharedPreferences `bridgey.updates` | `channel`, `last_checked_at`, `snoozed_version_code`, `snoozed_until`, `notified_version_code` (Beta 1, 696a99d); `skipped_version_code` (Beta 11, 182a07b) | Beta 1 | `bridgey.updates.xml` |
| Reconnect address book | SharedPreferences `bridgey.reconnect`, key `address_book_v1` | JSON `{id: {lastConnectedAt?, addresses: [{host, port, source, lastSeen}]}}`, dates in ms | Beta 8 (06e8914) | `beta.8/` on, `bridgey.reconnect.xml` |
| Activity stream | `noBackupFilesDir/activity-stream.json` (owner only) | Array of `{id, kind, deviceId, deviceName, fileName, preview, appName, sensitive, count, at}`, dates in ms | Beta 2 (6030623, a992670) | `activity/activity-stream.beta.2.json` |
| | | Adds `automatic` and the `clipboard_receive_failed` kind | Beta 4 (c3edc84) | `activity-stream.beta.4.json` |
| | | Adds `bytes`, `content` and the `clip_*` kinds | Beta 5 (0982ca4) | `activity-stream.beta.5.json` |
| | | Adds `fileCount`, `destination`, `detail` and the `folder_*` kinds | Beta 10 (af501f7) | `activity-stream.beta.10.json` |
| Folder journals (receiver) | `noBackupFilesDir/folder-transfers/<id>.journal` (owner only) | Text: header `v1 <peer> <sha> <createdAt> <place> <choice> <rootName> <rootUri> <label> <oneOffTree>`, then `d`, `p`, `r`, `f`, `x` lines; URL-encoded fields; last progress is the file's modification time | Beta 10 (b381592, af501f7) | `folder-transfers/` |
| | | Header adds `<layoutSha256> <files> <bytes>` at the end; adds `k <entry> <partUri> <size> <sha256> <length> <prefixSha256>` lines | 1.2 | `folder-transfers-1.2/` |
| Notification history (optional, off) | `noBackupFilesDir/notification-history/history.db` and `key`; Keystore alias `bridgey.notification_history.wrap.v1`; SharedPreferences `bridgey.notification_history` (`on`, `since`, `view`, `excluded`) | SQLite, version 1: `entries (id, at, data)`, `at` in ms, `data` = 12-byte nonce and AES-256-GCM of the entry (HistoryCodec, its first byte is the format); a row that does not open is skipped, a damaged file, another version or a lost key starts empty | After 1.1.0-beta.2 | built in the test |
| Clipboard cache | `noBackupFilesDir/clipboard-cache/<offerId>/offer.json`, `<index>/data`, `complete`, `handed-out` | `offer.json`: `{offer: {version: 1, offerId, createdAt, sensitive?, items: [...]}, deviceId, peerName, receivedAt}` | Beta 5 (f5229f8, 0982ca4) | `clipboard-cache/` |
| Clipboard history | `noBackupFilesDir/clipboard-history/index.json` and one `<id>.<extension>` per item (owner only); `clipboard_history_paused` in `bridgey.ui` | Array of `{id, kind, direction, deviceId, deviceName, at, snippet, file, mime, bytes, width, height, hash, pinned}`, dates in ms; bad items dropped one by one | After 1.1.0-beta.2 | built in the test |
| Folder journals (sender) | `noBackupFilesDir/folder-sends/<id>.plan` and `<id>.done` (owner only) | `.plan`: JSON `{v: 1, id, peer, peerName, root, into, download, skipped, created, release, entries: [[type, path, size, sha256, modified, sourceUri]]}` (`""` and `-1` for none); `.done`: one confirmed entry index per line; last progress is the later modification time. A plan this build cannot read is removed | 0.8.0-rr.1 (02b09ed) | `folder-sends/` |
| | | Written before the first offer: `.plan` adds `marksAccept`, `.done` adds the line `a` once the device accepted. A plan without `marksAccept` counts as accepted | 1.2 | `FolderResumeTest` |
| Late cancels | `noBackupFilesDir/late-cancels.json` (owner only) | `{version: 1, cancels: [{peer, folder, id, at}]}`, `at` in ms; 24 hours, at most 200; a bad entry is dropped on its own | 1.2 | `late-cancels/` |
| Recent documents index | `noBackupFilesDir/document-index.json` (owner only) | JSON `{v: 1, builtAt, signature, items: [{p, d, n, s, m, t, u, l}]}`, dates in ms; a rebuildable cache, bad items dropped one by one, another version starts empty | 0.8.0-rr.1 (82d6e16) | `document-index/` |
| Attach sheet | SharedPreferences `bridgey.attach` | `tab` (`MEDIA`, `FILES`, `FOLDERS`), `target` (device id), `documents_card_dismissed`, `media_asked` | 0.8.0-rr.1 (e65b5b8) | `shared_prefs/0.8.0-rr.1/bridgey.attach.xml` |
| Mac actions lists | SharedPreferences `bridgey.mac_actions`, keys `catalog.<Mac id>` | The Mac's last `actions.catalog` as JSON `{version: 1, actions: [{id, title?, blocked?}], volume?}`; a list that does not parse or has another version is dropped on its own, and so is an entry with an id this build does not know | Merged after 0.8.0-rr.1-beta.1 (8c62f61) | `shared_prefs/automation/bridgey.mac_actions.xml` |
| Widgets | SharedPreferences `bridgey.widgets`, keys `widget.<appWidgetId>` | The Mac id a widget shows; no key follows the Mac selected in Bridgey | Merged after 0.8.0-rr.1-beta.1 (b166756) | `shared_prefs/automation/bridgey.widgets.xml` |
| Code model | `noBackupFilesDir/code-model/bridgey-otp-v<N>.gguf` and `.part`; SharedPreferences `bridgey.code_model` (`wanted`, `mobile_data`, `reading`, `crashes`, `accepted.at`, `accepted.terms`, `accepted.model`) | The model file, given its name only after its SHA-256 matched; a file of another size is ignored | 1.2 | Rebuildable download, built in `CodeModelFilesTest` |
| Camera photos | `cacheDir/camera/` | JPEGs waiting to be sent to the Mac that asked; removed after an hour | Merged after 0.8.0-rr.1-beta.1 (08b2a15) | Rebuildable cache, name pinned in `StorageNamesTest` |
| Phone control grants (which Macs may control this phone) | `noBackupFilesDir/phone-control-grants.json` (owner only, never synced) | `{version: 1, devices: {id: {mode (ask, always), key (64 hex, SHA-256 of the identity key)}}}`; Off was stored by removing the entry | 1.0 Beta 6 (b12651c7) | `phone-control/phone-control-grants.1.0.0-beta.6.json` |
| | | Adds `unattended` (Unattended access, a Boolean; missing reads as on, any other value, null included, as off) and `off` entries (an explicit Off; written without `key` when it stands for an entry that did not decode); a Mac without an entry, or with one for another key, is Default. An entry that does not decode is Off for that Mac whatever its key; a file that cannot be read, or has another version, turns the switch off and keeps every device ID it still names as Off | Unattended access (26 Nov) | `phone-control/phone-control-grants.malformed.json` |
| Other preferences | `bridgey.places` (Beta 10, 552f197), `bridgey.remote` (Beta 9, 24a55f7), `bridgey.screenshot` (Beta 11, 3ba3f65), `bridgey_codes` (Beta 13, 9e23012) | Owned by the Files, remote control and codes features; `bridgey.screenshot` is not read since 27 December 2026, only cleared by Reset | As listed | None yet (deferred) |

## Reset > Everything and the stored keys

Compared for 1.2: every key and file either app writes, against what Reset > Everything clears (`LocalDataReset` on both). On
the Mac Everything removes the whole `in.roundrobin.bridgey` folders and the `settings.`, `media.`, `shortcuts.`,
`setup.`, `send.` and `phoneFiles.` defaults; a new store on the phone, or a new key outside those prefixes on the Mac, has to
be added to `LocalDataReset` and to this page. These have no row above:

| Where | What it holds | Reset > Everything |
| --- | --- | --- |
| Mac defaults `agents.directDevices` (IDs), `agents.invitedDevices` (`{id: kind}`), `updates.mayForward` (IDs) | Servers and restricted devices; devices paired by link; devices that may pass updates on | Cleared with the pairings since 1.2. Reset > Settings keeps them: clearing them there would lift restrictions |
| Mac defaults `protocolPin.<id>`, `lanFirstPeer.<id>`, `sync.answers`, `reconnect.heldDevices` | The protocol each device is held to, network habits, first-sync answers, devices disconnected by hand | Cleared |
| Mac defaults `updates.remoteStart`, `updates.autoUpdateAll`, `updates.updateAllRun`, `updates.updateAllLater`, `updates.auto*`, `updates.pendingInstall`, `updates.notApplied`, `panel.layout`, `whatsNew.*`, `legacyPreferencesMigrated`, `reset.pending` | Update choices and records, the panel's layout, what was shown | Cleared |
| Mac defaults `developer.menu`; phone `bridgey_developer` | The hidden developer menu is on | Cleared since 1.2 |
| Mac defaults `install.defaultsGeneration`; phone `bridgey.install` | Which feature defaults this install started with | Kept on purpose: a reset goes back to this install's own defaults |
| Mac defaults `handoff.prior`, `findMac.restoreVolume`; phone `noBackupFilesDir/call-media-mute.json` | A system setting, volume or sound to put back | Kept until it is put back |
| Mac defaults `trust.defaultsMigrated` | The oldest trust keys were imported | Kept; names no device |
| Mac `Messages/`, `Phonebook/`, `ClipboardHistory/`, `connect-v1.json`, `connect-core-state.json`, `agents-state.json`, `agents-codes-activity.json` | Text messages, contacts and calls, copied items, Connect away from home, servers' activity | Cleared. The first three, the clipboard cache and `notification-history.json` stay out of Time Machine since 1.2 |
| Phone `bridgey.trust`: `peer.<id>.platform`, `tailnet`, `pairedBy`, `inviteRestricted`, `mayForward`, `protocol`, `lanFirst` | What each trusted device is and may do | Cleared with the file |
| Phone `bridgey.agents`, `bridgey.agents.grants`, `noBackupFilesDir/agents/` | What each server may do, its questions and its log | Cleared |
| Phone `bridgey.connect`; Keystore `bridgey.connect.wrap.v1`, `bridgey.connect.node.p256.v1`; `noBackupFilesDir/connect-core-state.json` | Connect away from home | Cleared |
| Mac defaults `settings.sync.*`; phone `bridgey.sync` | Settings sync: records, switches, which device each record came from (`notes`), what stays only on this device (`excluded`), the device list's changes already dealt with (`list.seen`) | Cleared, by Reset > Settings too |
| Phone `bridgey.sync.answers`, `bridgey.setup`, `bridgey.whats_new`, `bridgey.updates.run`, `bridgey.sms.asked` | First-sync answers, setup, what was shown, the last update run, permissions asked for | Cleared |
| Phone `noBackupFilesDir/file-resume.json` | Single files that can go on: names, sizes and the device each came from | Cleared since 1.2 |
| Phone `noBackupFilesDir/waiting-files.json`, `filesDir/shared-files/` | Files that wait for a device | Cleared |

## Known gaps (to close before 1.0)

- On the Mac, notification history, the remote control audit and the reconnect address book are
  read with strict decoding: one entry that does not decode (for example an address `source` a
  newer build added) drops the whole file. History and the audit start empty and the next write
  replaces the file; the address book is rebuilt from Bonjour and connections.
- On Android, an address book entry that is not a JSON object drops the whole book (a bad address
  inside an entry is dropped on its own).
- The Android preferences of Files places, remote control and code access have
  no migration fixtures yet.
- A macOS downgrade below Beta 8 loses pairing in the older build (see Downgrades).

### Linux

The Linux app (from M1) writes these; it has no released build yet, so there is nothing older to read.

| Store | Where | Shape | Introduced | Fixture |
| --- | --- | --- | --- | --- |
| Pairing state | `~/.local/share/in.roundrobin.bridgey/core/*.json` (folder 0700, files 0600) | rust/client's `FileStorage`: the identity key, the trusted devices, Connect away from home's secrets and the resume records, as the agent CLI keeps them | Linux M1 | (rust/client's own tests) |
| | `trust.json` there, and Windows' and iOS's `trust` value | `{version: 1, devices, guests}`: `guests` holds the devices paired for a while, as on the Mac | 1.2 | `core/trust.1.1.json`, `core/trust.guest.json` (`rust/client/src/trust.rs`) |
| Settings sync (rust/client: Windows and Linux) | key `settings-sync` in the client's storage | `{version: 1, records, origins, settled, pinned, answers, seen}`; missing or unreadable: every setting starts as not chosen, or chosen where it is not the default, and nothing here changes | 1.2 | (absent from every older version) |
| Interrupted transfers (rust/client, so Windows and iOS too, in their own storage) | keys `send-resume`, `send-confirming`, `folder-sends`, `folder-send-<id>`, `folder-receives`, `folder-receive-<id>`; `file-resume` records add `folder?` and `transfer?` | JSON: paths, names, sizes, change times, hashes and progress, never contents; 24 hours; a value this build cannot read is dropped | 1.2 | `migrations/client/send-resume.json`, `folder-journals.json` |
| Settings | `~/.local/share/in.roundrobin.bridgey/settings.json` (0600) | camelCase JSON, one key per setting; a missing key reads as its default, a key of the wrong type falls back to its default on its own, unknown keys are ignored | Linux M1 | `settings.m1.json` (`linux/src/settings.rs`) |
| Account sign-in | `~/.local/share/in.roundrobin.bridgey/core/signin.json` (0600); no file while signed out. Windows: `signin.dat` in the data folder, the same JSON under DPAPI | `{refresh, id?, email, person?, browser}`: the refresh and ID tokens, the address for the screen, whose account it is, and whether the browser was used. A file that cannot be read means signed out; the list of devices is not in it | 1.2 | built in the test (`linux/src/accounts.rs`, `AccountTests.cs`) |
| Notification history (optional, off) | `notification-history.json` beside it (0600) | an array of notifications without codes or icons; 7 days, 200 items; a bad entry is dropped on its own | Linux M1 | (`linux/src/history.rs` tests) |

### Accounts and Continue with Tailscale (every platform)

A build with `ACCOUNTS_ENABLED=0` in `rr-edition.properties` writes none of these and none of the account files above.

| Store | Where | Shape | Introduced | Fixture |
| --- | --- | --- | --- | --- |
| Account state (v1) | The session client's storage, `account`, beside `identity` (Windows, Linux, iPhone). The Mac and Android keep the same text where they keep the identity key's data | JSON text from `rust/proto/src/account/engine.rs`: `version` 1, the signed list as it travels, box keys, this device's seed, settings and own data. A missing field has its default, an unknown one is ignored | 1.2 | `protocol/test-vectors/migrations/client/account.v1.json`, read by `migration_state_v1_is_read_whole` in `rust/proto/src/account/tests.rs` |
| Trusted device, `account` | A field of each record in `trust` | `list` or `code`; absent for a device that is on no list. A device waiting for a check is never written: an older build would read it as trusted | 1.2 | `rust/client/src/trust.rs` tests |
