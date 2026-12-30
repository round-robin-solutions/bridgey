# Bridgey Protocol v1 compatibility contract

Status: **frozen since 27 November 2026.** This is the contract for the native newline JSON transport that Bridgey
0.5/0.6 and Bridgey by Round Robin speak. The `v1` column in the tables below (core, extension, draft or deprecated)
says what is frozen: core and extension entries are, drafts may still change. [protocol-v1.md](protocol-v1.md) has the
freeze and its rules, and [protocol.md](protocol.md) the design and behaviour of each feature.

The machine-readable copy is [`protocol/messages.json`](../protocol/messages.json). It is the source:
the tables at the end of this page are generated from it with
`python3 protocol/tools/contract.py --write`, and `--check` fails when they are stale.

## What 1.0 freezes

- **Framing.** One UTF-8 JSON object per line, ended by LF (a CR before the LF is ignored), at most
  65,536 bytes per frame before decoding and at most 32 levels of JSON nesting. Frames are strict
  RFC 8259 JSON: no comments, single quotes, unquoted names or trailing commas, and no lone surrogate
  escapes. Both clients run the same strict check before parsing, so they accept exactly the same
  frames. Duplicate names are undefined; senders must not produce them. TCP port 42458,
  Bonjour service `_bridgey._tcp`.
- **Envelope.** The outer object has `kind` (1 to 64 bytes) and `sessionId` (at most 128 bytes;
  empty only in a `pairing.cancel` sent before the session ID is known) plus optional string fields
  and an integer `sequence`. Each field has one type. A wrong type, a missing `kind` or `sessionId`,
  invalid UTF-8, a frame that is not a JSON object, or a frame over either limit closes the session
  before any message is dispatched.
- **Every message kind** in the tables below with status `upstream-v1`: its direction, its envelope
  fields, its payload fields, their types and limits, and its meaning.
- **Pairing and encryption**: ephemeral P-256 ECDH, HKDF-SHA-256 with the SHA-256 of the session ID as salt and
  `bridgey-pairing-v1` as info, AES-GCM payloads (base64 `nonce` and `ciphertext`), the six-digit
  code and the signed transcript. See [protocol.md](protocol.md) and [SECURITY.md](../SECURITY.md).

## Statuses

| Status | Meaning |
| --- | --- |
| `upstream-v1` | Shipped by upstream Bridgey 0.5/0.6 (baseline 0.6.0-rc.2). Changed only through a new feature key, because upstream peers depend on it; frozen at 1.0. |
| `edition-extension` | An optional field this edition adds to an `upstream-v1` message (for example `targetDeviceId` on `pairing.offer`, `smsDefaultApp` on `notifications.post`). Upstream peers ignore it; it never changes the meaning of the fields they know. |
| `edition-draft` | Edition only, gated by a `*_draft1` feature key and sent only to a peer whose latest `features.update` shows that key `true`. It may still change; when upstream accepts it, it moves to a final key (below). |
| `retired` | No longer sent or advertised. Receivers keep ignoring it, and the key and kinds are never reused. None yet. |
| `designed` | Specified in [protocol.md](protocol.md) but not built by either client yet. Never sent. None now (settings sync was the last, built in v0.10). |

## Compatibility rules

1. **Unknown kinds are ignored.** A receiver that does not know a `kind` drops the message and keeps
   the session. Never close a session because of an unknown kind; that is what lets new features
   ship without breaking older peers.
2. **Unknown fields are ignored**, in the envelope and in payloads. New fields are always optional.
   A field never changes type or meaning; a different meaning needs a new field name or a new kind.
3. **Feature negotiation gates everything new.** Each peer sends an encrypted `features.update`
   with a complete map of booleans after pairing and whenever local policy changes. A feature is
   available only when both peers report `true`. The original keys (`clipboard`, `files`,
   `notifications`, `battery`, `find_device`) must be present; every later key is optional and a
   missing key means `false`. A sender must not send a gated message to a peer whose latest map does
   not show its key `true`; a receiver that gets one anyway answers its `*.rejected` form when there
   is one, resends `features.update`, and otherwise ignores it.
4. **Limits only get stricter through a key.** A receiver never accepts less than the limits in this
   contract from a peer that advertises the feature. Raising a limit needs a new key, so an older
   peer is never sent something it would reject.
5. **Drafts carry a version suffix.** Edition drafts use keys like `clipboard_files_draft1`. If the
   draft changes incompatibly it becomes `_draft2` and both keys may be advertised during a
   transition.
6. **Retiring a key.** To retire a feature key: (a) stop sending its messages and advertise the key
   as `false` for at least one release on the Stable channel; (b) then stop advertising it; (c) keep ignoring its
   messages forever (rule 1) and never reuse the key or its message kinds with a different meaning.
   Mark it `retired` in `protocol/messages.json` instead of deleting it.
7. **Promoting a draft upstream.** When upstream accepts a draft, the final key (for example
   `folders`) is added next to the draft key. Clients advertise both during at least one release on
   the Stable channel and prefer the final key; then the draft key is retired by rule 6.
8. **Malformed is not unknown.** Inside a known kind, a payload that is over its limit or fails
   validation is dropped (or answered with that feature's error message). A payload that fails
   decryption closes the session for `upstream-v1` messages and for folders, places, browsing and settings sync, as in
   upstream; clipboard offers, codes, remote input, the automation drafts (Mac actions, Focus sync,
   phone camera), Update all, screen sharing and text messages drop it and keep the session.
9. **Replay.** Encrypted messages with a `messageId` go through one per-session window of the last
   256 accepted IDs (oldest evicted first); a repeated ID is not executed again. Quick actions,
   remote input and screen sharing streams use a sequence high-water mark instead, so their volume cannot push other IDs out of
   the window; `actions.run` passes the window and then its own per-session sequence. Nothing is replayable across sessions because every session has its own key.
10. **Major versions.** Anything that changes framing, authentication or required behaviour for all
    peers is a new protocol version, negotiated before use (the future `core.hello` design in
    [protocol.md](protocol.md)). Until then the protocol is v1.

## How the contract is enforced

- `protocol/messages.json` lists every message kind. On Android, `ProtocolContractTest` and on macOS
  `ProtocolContractTests` scan the app sources for every kind the code sends or handles and fail when
  one is missing from the file, or when the file says a platform implements a kind its code never
  mentions. They also check that every feature key the app advertises is listed. `rust/client`
  (`contract_lists_the_kinds_this_client_uses`) and the `bridgey` command (`rust/cli/src/contract_tests.rs`, which also
  checks that each kind's direction fits an agent and that its feature keys are listed) do the same. Adding a message
  without documenting it fails the build's tests.
- `contract.py` fails when a `features.update` map could break the size rule (more than 128 listed keys, or a key over
  64 bytes) and when app sources on any platform name a `_draftN` key the file does not list.
- `python3 -m unittest discover -s scripts/rr/tests` runs `test_protocol_contract.py`, which validates
  the file and fails when the tables on this page are stale.
- Golden vectors in [`protocol/test-vectors/protocol-v1.json`](../protocol/test-vectors/protocol-v1.json)
  are decoded by both test suites with the same expected results: valid and invalid frames, also decoded
  by `rust/client` (among them one for each core and upstream kind that no other vector covered), and
  key payloads (`features.update`, `clipboard.rich`, `clipboard.offer`, `battery.update`,
  `calls.request`, remote input, Files 2.0 browse refs, and the automation drafts:
  `focus.state` on both, `actions.catalog`, `actions.result` and `camera.request` on the phone,
  `actions.run` and `camera.status` on the Mac, with each sending platform's own encoding checked
  against the same plaintext; Update all: `updates.status`, `updates.start` and `updates.result` on
  both, which also write the same plaintext for the vectors marked `write`; screen sharing:
  `screen.request` and the Mac's stream messages on the phone, `screen.status`, the phone's stream
  messages and the binary `screen.frame` header on the Mac; and Text messages: the `sms.*` requests
  and `sms.send` on the phone, `sms.status`, a page's message object, `sms.send_status`,
  `sms.mark_read_result` and `sms.blocked_numbers_result` on the Mac). `mac_actions_draft1` and `camera_draft1` are switches in the apps but
  draft keys on the wire: the vectors pin them once, under the draft keys, and like every draft key
  they read `true` only for JSON `true`. (`remote_input_draft1` predates the shared draft list: a
  non-boolean value still closes the session.) Settings sync (v0.10): both decode `settings.snapshot` and `settings.update` payloads alike
  (`settingsPayload`: records kept, entries skipped one by one, the first-connect flags, invalid messages, unsupported
  schemas), pick the same winner between two records (`settingsMerge`), treat a snapshot record alike (`settingsSnapshot`),
  pick the same device to ask on a first connect (`settingsAsker`) and stamp a local edit alike (`settingsStamp`).
  Extension kinds that had no vector until the v1 gaps work (`clipboardFetch` to `settingsError`) are checked by every
  platform that writes or reads each kind (`ExtensionVectorsTest`, `ExtensionVectorsTests`, `rust/client`).
- The Mac controls the phone (`phone_control_draft1`): [`protocol/test-vectors/phone-control-v1.json`](../protocol/test-vectors/phone-control-v1.json)
  (written by `protocol/tools/phone_control_vectors.py`) pins the `control` object of `screen.start`, `screen.geometry` and both forms of
  `screen.control`, each side's capabilities and their negotiation, and where a position lands on the phone's display. Android
  (`PhoneControlVectorsTest`) and the Mac (`PhoneControlVectorsTests`) check it; the touch and navigate input packets are in the
  shared contract's `screen-control-v1.json`, which Rust, Kotlin and Swift all check.
- Resuming files (`files_resume_draft1`): [`protocol/test-vectors/files-resume-v1.json`](../protocol/test-vectors/files-resume-v1.json)
  pins the prefix hashes, both payloads, the receiver's and the sender's decisions, retention and the designed folder
  rules. `rust/client`, Android (`FileResumeVectorTest`) and the Mac (`FileResumeVectorTests`) check every vector, and
  [`session-client-resume-v1.json`](../protocol/test-vectors/session-client-resume-v1.json), a resume recorded between
  two session clients, is opened frame by frame by `SessionClientResumeVectorTest` and `SessionClientResumeVectorTests`.
- Agent devices: [`protocol/test-vectors/agent-v1.json`](../protocol/test-vectors/agent-v1.json) (written by
  `protocol/tools/agent_vectors.py`) pins every agent kind; the phone (`AgentVectorsTest`) and the `bridgey` command
  (`payloads.rs`, `detect.rs`, `invite.rs`) check each group they write or read, the Mac (`AgentsMirrorTests`) the grants
  and its mirror kinds. [`agents-mirror-v1.json`](../protocol/test-vectors/agents-mirror-v1.json) pins `agents.state`
  and `codes.read`, written by the phone and read by the Mac.
- Media of every device (`media_peers_draft1`): [`protocol/test-vectors/media-peers-v1.json`](../protocol/test-vectors/media-peers-v1.json)
  (written by `protocol/tools/media_vectors.py`) pins which `media.state` payloads a viewer keeps and which media commands a
  player's device runs; Android (`PhoneMediaTest`) and the Mac (`MediaDevicesTests`) check it.
- What each device does with settings it did not change (`settings_sync_draft1`): [`protocol/test-vectors/settings-sync-1.2.json`](../protocol/test-vectors/settings-sync-1.2.json)
- Contacts and call history on a computer (`contacts_sync_draft1`, `call_history_sync_draft1`):
  [`protocol/test-vectors/contacts-sync-v1.json`](../protocol/test-vectors/contacts-sync-v1.json) (written by
  `protocol/tools/contacts_vectors.py`) pins the requests, statuses and pages, the ranges of calls still on the phone, when two
  written numbers are one and what a search finds; Android (`PhonebookProtocolTest`), the Mac (`PhonebookTests`) and
  `rust/client` check it.
- Phone files: [`protocol/test-vectors/browse-v1.json`](../protocol/test-vectors/browse-v1.json) (written by
  `protocol/tools/browse_vectors.py`) pins the listing pages, download, thumbnail, preview and range answers and the
  media requests; Android (`BrowseVectorsTest`) and the Mac (`BrowseVectorsTests`) check it.
- Sessions recorded between two `rust/client` peers (`session-client-*.json`) are opened frame by frame on
  Android and the Mac; they cover pairing, `features.update`, clipboard, files, battery, find device,
  notifications, `codes.*`, `quick.*` and `media.state`.
- The proposed v1 freeze ([protocol-v1.md](protocol-v1.md#how-the-freeze-is-checked)):
  `protocol/tools/v1_freeze.py --check` compares every v1-frozen entry and vector with
  `protocol/v1-baseline.json`. `test_protocol_v1_freeze.py` reports what changed and fails only once the
  freeze is switched on.
- Fuzz tests on both platforms feed random bytes, truncated and oversized frames, wrong types,
  unknown kinds, replayed IDs and huge counts to the frame decoder and the payload decoders, and
  check that nothing crashes, memory stays bounded and a valid message still works afterwards. The
  normal runs use a bounded iteration count; set `BRIDGEY_FUZZ_ITERATIONS` (and on Android also
  `-Pfuzz=N`) for long runs.

## Changing the protocol

1. Write the change in [protocol.md](protocol.md) first, then add or update the entry in
   `protocol/messages.json` and run `python3 protocol/tools/contract.py --write`.
2. Add golden vectors for the new payload to `protocol/test-vectors/` and decode them on both
   platforms.
3. A new kind needs a feature key (rule 3) unless it only answers a message that already has one.
4. Give a new entry `"v1": "draft"`. A new payload field on a core or extension message that a draft key gates goes in
   that message's `v1DraftFields`. Changing a frozen entry follows [protocol-v1.md](protocol-v1.md#versioning-after-v1).

## Reference

<!-- BEGIN GENERATED: protocol/tools/contract.py --write -->

v1 statuses ([protocol-v1.md](protocol-v1.md), frozen): feature keys 6 core, 28 extension, 23 draft; message kinds 30 core, 130 extension, 66 draft.

### Feature keys

| Key | Status | v1 (proposed) | Required in the map | Missing means |
| --- | --- | --- | --- | --- |
| `clipboard` | upstream-v1 | core | yes | close (invalid feature state) |
| `files` | upstream-v1 | core | yes | close (invalid feature state) |
| `notifications` | upstream-v1 | core | yes | close (invalid feature state) |
| `battery` | upstream-v1 | core | yes | close (invalid feature state) |
| `find_device` | upstream-v1 | core | yes | close (invalid feature state) |
| `ping` | upstream-v1 | extension | no | false |
| `links` | upstream-v1 | extension | no | false |
| `media` | upstream-v1 | extension | no | false |
| `calls` | upstream-v1 | extension | no | false |
| `clipboard_files_draft1` | edition-draft | extension | no | false |
| `remote_input_draft1` | edition-draft | extension | no | false |
| `sms_codes_draft1` | edition-draft | extension | no | false |
| `email_codes_draft1` | edition-draft | extension | no | false |
| `folders_draft1` | edition-draft | extension | no | false |
| `places_draft1` | edition-draft | extension | no | false |
| `files_browse_draft1` | edition-draft | extension | no | false |
| `folders_receive_draft1` | edition-draft | extension | no | false |
| `mac_actions_draft1` | edition-draft | extension | no | false |
| `links_open_draft1` | edition-draft | extension | no | false |
| `focus_sync_draft1` | edition-draft | extension | no | false |
| `camera_draft1` | edition-draft | extension | no | false |
| `updates_draft1` | edition-draft | extension | no | false |
| `screen_draft1` | edition-draft | draft | no | false |
| `screen_control_draft1` | edition-draft | draft | no | false |
| `phone_control_draft1` | edition-draft | draft | no | false |
| `files_fast_draft1` | edition-draft | core | no | false |
| `files_resume_draft1` | edition-draft | draft | no | false |
| `files_large_draft1` | edition-draft | draft | no | false |
| `files_parallel_draft1` | edition-draft | draft | no | false |
| `sms_draft1` | edition-draft | extension | no | false |
| `settings_sync_draft1` | edition-draft | extension | no | false |
| `connect_draft1` | edition-draft | extension | no | false |
| `lan_first_draft1` | edition-draft | draft | no | false |
| `lan_first_draft2` | edition-draft | draft | no | false |
| `agent_draft1` | edition-draft | extension | no | false |
| `notify_draft1` | edition-draft | extension | no | false |
| `ask_draft1` | edition-draft | extension | no | false |
| `clipboard_request_draft1` | edition-draft | extension | no | false |
| `agent_codes_draft1` | edition-draft | extension | no | false |
| `agents_mirror_draft1` | edition-draft | extension | no | false |
| `codes_detect_draft1` | edition-draft | extension | no | false |
| `agent_notifications_draft1` | edition-draft | extension | no | false |
| `call_quiet_draft1` | edition-draft | draft | no | false |
| `dialer_draft1` | edition-draft | draft | no | false |
| `device_presence_draft1` | edition-draft | draft | no | false |
| `share_receive_draft1` | edition-draft | draft | no | false |
| `notification_routing_draft1` | edition-draft | draft | no | false |
| `handoff_takeover_draft1` | edition-draft | draft | no | false |
| `notification_app_off_draft1` | edition-draft | draft | no | false |
| `remote_edit_draft1` | edition-draft | draft | no | false |
| `machine_files_draft1` | edition-draft | draft | no | false |
| `media_peers_draft1` | edition-draft | draft | no | false |
| `contacts_sync_draft1` | edition-draft | draft | no | false |
| `call_history_sync_draft1` | edition-draft | draft | no | false |
| `mesh_draft1` | edition-draft | draft | no | false |
| `guest_draft1` | edition-draft | draft | no | false |
| `account_draft1` | edition-draft | draft | no | false |

### Envelope fields

| Field | Type | Required | Limits and notes |
| --- | --- | --- | --- |
| `kind` | string | yes | minBytes 1; maxBytes 64 |
| `sessionId` | string | yes | maxBytes 128; empty only in pairing.cancel sent before the session ID is known |
| `messageId` | string | no | UUID; required by every encrypted message that uses the replay window. An empty optional string counts as absent |
| `deviceId` | string | no |  |
| `deviceName` | string | no |  |
| `publicKey` | string | no | base64 X9.63 P-256 ephemeral key |
| `identityKey` | string | no | base64 P-256 long-term signing key |
| `proof` | string | no |  |
| `signature` | string | no |  |
| `nonce` | string | no | base64 12-byte AES-GCM nonce |
| `ciphertext` | string | no | base64 AES-GCM ciphertext plus 16-byte tag |
| `transferId` | string | no |  |
| `sequence` | integer | no | min -9007199254740991; max 9007199254740991; an integral JSON number; each kind checks its own range |
| `targetDeviceId` | string | no | edition-extension |
| `commitment` | string | no | protocol 2: base64 SHA-256 commitment to the first-pairing offer's ephemeral key, opened by pairing.reveal; edition-extension |
| `protocolVersion` | integer | no | in pairing.offer and pairing.answer: the highest protocol the sender speaks; absent means 1; edition-extension |
| `reason` | string | no | maxBytes 32; in pairing.cancel: mismatch, cancelled, timeout, busy, rate_limited, not_armed, needs_protocol_2 or not_trusted; older peers send none; edition-extension |
| `tag` | string | no | protocol 2: base64 HMAC-SHA-256 over the sender's device ID and every other envelope field, on every frame after pairing when both ends sent protocolVersion 2; edition-extension |

### Messages

226 kinds. Envelope fields ending in `?` are optional. "Replay" is `messageId` (the shared 256-entry window), `sequence` (a per-feature or per-session high-water mark) or none.

#### `pairing.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `pairing.offer` | upstream-v1 | core | either | none | no | none | frame | sessionId, deviceId, deviceName, publicKey?, targetDeviceId?, commitment?, protocolVersion? | android, macos, cli, client |
| `pairing.answer` | upstream-v1 | core | either | none | no | none | frame | sessionId, deviceId, deviceName, publicKey, protocolVersion? | android, macos, cli, client |
| `pairing.reveal` | edition-extension | core | either | none | no | none | frame | sessionId, publicKey | android, macos, cli, client |
| `pairing.confirm` | upstream-v1 | core | either | none | no | none | frame | sessionId, deviceId, identityKey, proof, signature | android, macos, cli, client |
| `pairing.cancel` | upstream-v1 | core | either | none | no | none | frame | sessionId, reason?, tag? | android, macos, cli, client |

`pairing.offer`

Sent by the side that dials. targetDeviceId (edition extension) names the trusted peer a reconnect is for; any other receiver closes quietly. Protocol 2: a first pairing sends commitment instead of publicKey, and reveals the key in pairing.reveal after the answer.

`pairing.reveal`

Protocol 2 first pairing: the initiator's ephemeral key after the answer. The responder checks it against the offer's commitment and fails the pairing on a mismatch.

`pairing.confirm`

proof is an HMAC under the pairing key; signature is P-256 over the session transcript.

`pairing.cancel`

Ends only the session it arrives on. reason (edition extension) says why, for the other screen. Tagged when the sender has an envelope key; after authentication only a tagged cancel is taken.

#### `heartbeat.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `heartbeat.ping` | upstream-v1 | core | either | none | no | none | frame | sessionId, messageId | android, macos, cli, client |
| `heartbeat.pong` | upstream-v1 | core | either | none | no | none | frame | sessionId, messageId | android, macos, cli, client |

`heartbeat.ping`

Answered by `heartbeat.pong`.

`heartbeat.pong`

messageId echoes the ping's. Connection health (both apps) times the round trip from it; health puts nothing new on the wire and has no feature key.

#### `features.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `features.update` | upstream-v1 | core | either | none | yes | messageId | frame | sessionId, messageId, nonce, ciphertext | android, macos, cli, client |

`features.update`

- `version`: integer, 1
- `features`: object of feature key to boolean; see features

Sent after pairing and whenever local policy changes. A feature is available only when both peers report true.

#### `clipboard.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `clipboard.update` | upstream-v1 | core | either | clipboard | yes | messageId | 32,768 B | sessionId, messageId, nonce, ciphertext | android, macos, cli, client |
| `clipboard.rich` | upstream-v1 | core | either | clipboard | yes | messageId | 32,768 B | sessionId, messageId, nonce, ciphertext | android, macos, cli, client |
| `clipboard.ack` | upstream-v1 | core | either | clipboard | no | none | frame | sessionId, messageId | android, macos, cli, client |
| `clipboard.rejected` | upstream-v1 | core | either | clipboard | no | none | frame | sessionId, messageId | android, macos, cli, client |
| `clipboard.offer` | edition-draft | extension | either | clipboard_files_draft1 | yes | messageId | 40,960 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `clipboard.fetch` | edition-draft | extension | either | clipboard_files_draft1 | yes | messageId | frame | sessionId, messageId, transferId, nonce, ciphertext | android, macos |
| `clipboard.error` | edition-draft | extension | either | clipboard_files_draft1 | yes | messageId | frame | sessionId, messageId, transferId, nonce, ciphertext | android, macos |
| `clipboard.request` | edition-draft | extension | agent-to-phone | clipboard_request_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `clipboard.response` | edition-draft | extension | phone-to-agent | clipboard_request_draft1 | yes | messageId | 40,960 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `clipboard.share` | edition-draft | draft | phone-to-mac | share_receive_draft1 | yes | messageId | 32,768 B | sessionId, messageId, nonce, ciphertext | android, macos |

`clipboard.update`

- `(raw)`: UTF-8 text, not JSON, 1 to 32,768 bytes

Answered by `clipboard.ack`, `clipboard.rejected`.

`clipboard.rich`

- `version`: integer, 1
- `text`: string, required, not empty
- `html`: string, optional

Answered by `clipboard.ack`, `clipboard.rejected`.

text plus html at most 32 KiB.

`clipboard.ack`

messageId is the acknowledged message's ID.

`clipboard.rejected`

Clipboard is off locally; followed by features.update.

`clipboard.offer`

- `version`: integer, 1
- `offerId`: string, UUID
- `createdAt`: integer, Unix ms, >= 0
- `sensitive`: boolean, optional
- `items`: array of 1 to 100 {index, kind: text|html|image|file, mime (1 to 255 chars), name? (files, 1 to 255 chars), size (0 to 10 GiB), sha256? (base64 of 32 bytes), inline? (base64, all inline items at most 16 KiB decoded)}

Answered by `clipboard.ack`, `clipboard.rejected`.

`clipboard.fetch`

- `version`: integer, 1
- `offerId`: string, UUID
- `index`: integer, item index
- `transferId`: string, UUID chosen by the receiver

Answered by `files.offer`, `clipboard.error`.

`clipboard.error`

- `version`: integer, 1
- `offerId`: string
- `index`: integer
- `transferId`: string
- `code`: expired | changed | too_large | unavailable | disabled | busy

`clipboard.request`

- `version`: integer, 1
- `requestId`: string, UUID
- `expiresAt`: integer, Unix ms, at most 10 minutes ahead

Answered by `clipboard.response`, `agent.request_result`.

The phone asks with Send and Deny; Send opens Bridgey for a moment, because Android reads the clipboard only in the foreground. 10 an hour, 1 pending.

`clipboard.response`

- `version`: integer, 1
- `requestId`: string, UUID
- `status`: sent | declined | expired
- `text`: optional string, with sent
- `html`: optional string, with sent; text and html together at most 32 KiB

`clipboard.share`

- `(raw)`: UTF-8 text, not JSON, 1 to 32,768 bytes

Answered by `clipboard.ack`, `clipboard.rejected`.

Explicit Android share only. Requires Clipboard grants at both ends. Copies without rich HTML or execution; small notification contains only the sender name. Existing clipboard acknowledgement semantics. Older peers receive clipboard.update instead.

#### `files.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `files.offer` | upstream-v1 | core | either | files | yes | messageId | frame | sessionId, messageId, transferId, nonce, ciphertext | android, macos, cli, client |
| `files.accept` | upstream-v1 | core | either | files | no | none | frame | sessionId, transferId | android, macos, cli, client |
| `files.rejected` | upstream-v1 | core | either | files | no | none | frame | sessionId, transferId | android, macos, cli, client |
| `files.chunk` | upstream-v1 | core | either | files | yes | none | frame | sessionId, transferId, sequence, nonce, ciphertext | android, macos, cli, client |
| `files.chunk.ack` | upstream-v1 | core | either | files | no | none | frame | sessionId, transferId, sequence | android, macos, cli, client |
| `files.complete` | upstream-v1 | core | either | files | yes | messageId | frame | sessionId, messageId, transferId, nonce, ciphertext | android, macos, cli, client |
| `files.complete.ack` | upstream-v1 | core | either | files | no | none | frame | sessionId, transferId | android, macos, cli, client |
| `files.cancel` | upstream-v1 | core | either | files | no | none | frame | sessionId, transferId | android, macos, cli, client |
| `files.cancel.ack` | upstream-v1 | core | either | files | no | none | frame | sessionId, transferId | android, macos, cli, client |
| `files.resume` | edition-draft | draft | either | files_resume_draft1 | yes | messageId | 1,024 B | sessionId, messageId, transferId, nonce, ciphertext | android, macos, cli, client |
| `files.resume.ack` | edition-draft | draft | either | files_resume_draft1 | yes | messageId | 1,024 B | sessionId, messageId, transferId, nonce, ciphertext | android, macos, cli, client |
| `files.resume.wait` | edition-draft | draft | either | files_resume_draft1 | no | none | frame | sessionId, transferId | android, macos, cli, client |

`files.offer`

- `transferId`: string, UUID
- `name`: string, display name, last path component only
- `mimeType`: string
- `size`: integer, bytes >= 0
- `sha256`: string, base64 (optional for clipboard purpose)
- `purpose`: edition extension: "clipboard" with offerId and index
- `folderTransferId`: edition extension (folders_draft1)
- `entry`: edition extension: manifest index
- `path`: edition extension: manifest path
- `cameraRequestId`: edition extension (camera_draft1): string, UUID of the Mac's open camera.request that this photo answers; older Macs ignore it and simply receive a file
- `resumable`: edition extension (files_resume_draft1): boolean, true only to a peer that shows the key, on a single file of more than 1 MiB without purpose; the receiver may answer files.resume instead of files.accept
- `offset`: edition extension (files_resume_draft1): integer, only for the folder entry the receiver named as partial in folders.accept, and exactly its offset: chunks start there. Without it the entry comes from byte zero
- `machine`: edition extension (machine_files_draft1): object {batch (UUID), i (integer)}, only for a file of a batch the receiver planned (machine.request). The receiver places it by the batch and refuses an unknown one with files.cancel and an encrypted code

Outside the frozen v1 shape (gated by a draft key): `resumable`, `machine`, `offset`.

Answered by `files.accept`, `files.rejected`, `files.resume`.

`files.rejected`

Files is off locally; sent without decrypting the offer, followed by features.update.

`files.chunk`

- `(raw)`: file bytes, at most 24 KiB per chunk, sequence from 0 without gaps

Between peers that both advertise files_fast_draft1 every chunk is a binary frame of kind 1 instead (transport.binaryFrames): up to 1 MiB, no envelope, the transfer ID and sequence bound into the AES-GCM tag.

`files.chunk.ack`

Cumulative. The Mac keeps at most 64 chunks unacknowledged. With files_fast_draft1 the receiver acknowledges every binary chunk in every direction, and the sender keeps its unacknowledged bytes within a window that shrinks when the acknowledgements' round trip grows 40 ms over its minimum.

`files.complete`

- `transferId`: string
- `sha256`: string, base64 SHA-256 of all bytes

Answered by `files.complete.ack`.

`files.cancel`

Answered by `files.cancel.ack`.

Idempotent.

`files.resume`

- `version`: integer, 1
- `transferId`: string, the offer's, exactly
- `offset`: integer: a positive multiple of 1,048,576 not above the offer's size, or the size itself; the receiver's verified bytes
- `prefixSha256`: string, base64 SHA-256 of the file's first offset bytes

Answered by `files.resume.ack`.

From the receiver, instead of files.accept, to a files.offer marked resumable from a peer that shows files_resume_draft1, when it kept a partial of that size and SHA-256 from that device and has just read its bytes again and found them as recorded. Never names a path or a partial; the receiver chose it by the authenticated device and the content.

`files.resume.ack`

- `version`: integer, 1
- `transferId`: string
- `offset`: integer: the offset proposed (prefixSha256 matched the sender's own file) or 0 (from byte zero)
- `reason`: optional, with offset 0: mismatch, invalid or unreadable; a receiver reads any other reason as a plain 0

From the sender. Chunks follow from that offset with sequence 0 under the same transferId; files.complete as usual, and the receiver checks the whole file's SHA-256 before saving it. Any other offset makes the receiver cancel the file (files.cancel) and discard the partial.

`files.resume.wait`

From the receiver, every 30 seconds while it re-reads a kept partial before answering a files.offer marked resumable (up to 10 GiB). Each one starts the sender's 120-second wait for files.resume or files.accept again, so a slow re-read never makes the sender give up and cancel, which would delete the partial. The sender ignores it for any transfer that is not its offer still waiting for an answer. Outer only: it carries nothing but the transfer ID, and on a protocol 2 session the envelope tag authenticates it.

#### `notifications.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `notifications.post` | upstream-v1 | core | phone-to-mac | notifications | yes | messageId | frame | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `notifications.remove` | upstream-v1 | core | phone-to-mac | notifications | yes | messageId | frame | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `notifications.dismiss` | upstream-v1 | core | mac-to-phone | notifications | yes | messageId | frame | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `notifications.action` | upstream-v1 | core | mac-to-phone | notifications | yes | messageId | frame | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `notifications.app_off` | edition-draft | draft | mac-to-phone | notification_app_off_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `notifications.app_off.result` | edition-draft | draft | phone-to-mac | notification_app_off_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos |

`notifications.post`

- `packageName`: string, at most 256
- `applicationName`: string, at most 128
- `notificationId`: string, opaque, at most 512
- `title`: string, at most 1,024
- `text`: string, at most 8,192
- `timestamp`: integer, Unix ms
- `applicationIcon`: string, optional base64 PNG, at most 28 KiB encoded
- `callType`: optional: incoming | ongoing | screening | unknown
- `actions`: array of at most 4 {actionToken (at most 64), title (at most 64), allowsReply}
- `smsDefaultApp`: boolean, edition extension (sms_codes_draft1)
- `redacted`: boolean, edition extension, only with smsDefaultApp true or (email_codes_draft1) emailApp true
- `emailApp`: boolean, edition extension (email_codes_draft1), only to a Mac that shows the key: the notification came from a supported mail app (Gmail, Outlook, Proton Mail, Spark) and is not a group summary
- `preview`: string, optional, edition extension (email_codes_draft1), only with emailApp true: the expanded text (subject and body start), at most 600 UTF-16 units, cut only at whitespace; sent only when it looks like it holds a code. Never logged
- `smsReply`: boolean, edition extension (sms_draft1), only to a Mac that shows the key: the phone answers this notification by sms.send with notificationId
- `smsThreadId`: integer, optional, edition extension (sms_draft1): the conversation the message belongs to, when the phone found it
- `presentation`: optional alert | quiet, only when both peers advertise notification_routing_draft1; missing means alert. Quiet retains history/call state/code extraction but forbids banners, sound, call overlays, code floats and automatic code copying
- `eventId`: optional 64 lowercase hexadecimal SHA-256 characters, notification_routing_draft1 only, never with callType: opaque logical-message identity. Reposts retain ownership; a new message in a reused conversation notification chooses the current active/preferred Mac and may alert again.

Outside the frozen v1 shape (gated by a draft key): `presentation`, `eventId`.

Content is sensitive and never logged. Smart routing chooses one alert recipient on the phone; compatible other Macs receive quiet history. Legacy peers receive content only if chosen, since they cannot honor quiet. Alert ownership sticks per logical message; a new message event may choose the current Mac. Calls and non-message updates stay pinned until removal; call/media state uses its independent all-device protocol.

`notifications.remove`

- `notificationId`: string, at most 512
- `callEnded`: boolean, optional, edition extension

`notifications.dismiss`

- `notificationId`: string, at most 512

`notifications.action`

- `notificationId`: string, at most 512
- `actionToken`: string, at most 64
- `replyText`: string, optional, at most 4,096

Android runs only tokens it retained for the still active notification.

`notifications.app_off`

- `version`: integer, 1
- `requestId`: string, 1 to 64
- `packageName`: string, 1 to 256, an Android package the phone forwarded

Stop forwarding from the Mac's activity stream. The phone turns that app off for forwarding to every device (its Notification apps switch) and answers notifications.app_off.result. Only to a phone whose latest map shows notification_app_off_draft1. Package names are never logged.

`notifications.app_off.result`

- `version`: integer, 1
- `requestId`: string, the request's
- `ok`: boolean: the app is off for forwarding now (already off counts)
- `code`: optional, when not ok: unknown_app | notifications_off | invalid

#### `codes.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `codes.status` | edition-draft | extension | phone-to-mac | sms_codes_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `codes.link_request` | edition-draft | extension | mac-to-phone | sms_codes_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `codes.advertise` | edition-draft | extension | phone-to-mac | sms_codes_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `codes.advertise_result` | edition-draft | extension | mac-to-phone | sms_codes_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `codes.advertise_stop` | edition-draft | extension | phone-to-mac | sms_codes_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `codes.query` | edition-draft | extension | agent-to-phone | agent_codes_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `codes.result` | edition-draft | extension | phone-to-agent | agent_codes_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `codes.cancel` | edition-draft | extension | agent-to-phone | agent_codes_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `codes.candidate` | edition-draft | extension | phone-to-agent | codes_detect_draft1 | yes | messageId | 4,096 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `codes.detected` | edition-draft | extension | agent-to-phone | codes_detect_draft1 | yes | messageId | 512 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `codes.found` | edition-draft | extension | mac-to-phone | agents_mirror_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `codes.read` | edition-draft | extension | phone-to-mac | agents_mirror_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos |

`codes.status`

- `version`: integer, 1
- `status`: allowed | hidden | not_linked

`codes.link_request`

- `version`: integer, 1

`codes.advertise`

- `version`: integer, 1
- `serviceUuid`: string, random UUID per attempt

Answered by `codes.advertise_result`.

`codes.advertise_result`

- `version`: integer, 1
- `serviceUuid`: string
- `ok`: boolean
- `reason`: when not ok: bluetooth_off | unauthorized | unsupported | failed

`codes.advertise_stop`

- `version`: integer, 1
- `serviceUuid`: string
- `linked`: boolean

`codes.query`

- `version`: integer, 1
- `queryId`: string, UUID
- `service`: optional string, at most 64, matched case-insensitively
- `sinceMs`: integer, 0 to 3,600,000
- `newerThan`: optional integer, Unix ms
- `waitMs`: integer, 0 to 600,000
- `latestOnly`: boolean

Answered by `codes.result`, `agent.request_result`.

Each answered query is one codes.read audit entry on the phone and on the Mac. At most 2 held queries per agent.

`codes.result`

- `version`: integer, 1
- `queryId`: string, UUID
- `codes`: array of at most 20 {code, service, source (sms | email), app, postedAt, latest, replaced, via}, newest first
- `readers`: integer, devices reading codes for this phone right now: Macs, and agents with Detect codes on
- `timedOut`: boolean

`codes.cancel`

- `version`: integer, 1
- `queryId`: string, UUID

`codes.candidate`

- `version`: integer, 1
- `candidateId`: string, UUID
- `source`: sms (email is designed, not sent in phase 1)
- `app`: messages | gmail | outlook | proton | spark
- `sender`: string, at most 64 (the notification title, else the app's name)
- `text`: string, 1 to 600 UTF-16 units: the message with digit boxes joined, which passed the gate
- `postedAt`: integer, Unix ms

Answered by `codes.detected`.

Sent to one connected agent with Detect codes on, only while an agent has Read codes on and no Mac reads codes for this phone. One codes.detect audit entry on the phone and one on the agent; the text is never logged or stored.

`codes.detected`

- `version`: integer, 1
- `candidateId`: string, UUID (the candidate's)
- `outcome`: found | none | failed
- `code`: string, 4 to 12 letters or digits, with found only
- `reason`: optional string, at most 32, with failed only

Taken once per candidate, from the device it was sent to, within 30 seconds. The phone runs the guard on the code against the candidate text and sets the service itself, then keeps it like a Mac's codes.found.

`codes.found`

- `version`: integer, 1
- `foundId`: string, UUID
- `code`: string, 4 to 12 characters
- `service`: string, at most 64
- `serviceKey`: string, 1 to 64 (the sender, lowercased, when the Mac knows no service)
- `source`: sms | email
- `app`: messages | gmail | outlook | proton | spark
- `notificationId`: string, at most 512
- `postedAt`: integer, Unix ms

Only while the phone's latest agents.state lists an agent with Codes on. The phone keeps codes in memory for 15 minutes (at most 50), folded by serviceKey and code.

`codes.read`

- `version`: integer, 1
- `deviceId`: string, the agent
- `deviceName`: string
- `service`: string
- `source`: sms | email
- `app`: string
- `at`: integer, Unix ms
- `count`: integer

Never the code.

#### `quick.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `quick.request` | upstream-v1 | extension | either | links \| media | yes | sequence | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `quick.result` | upstream-v1 | extension | either | links \| media | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |

`quick.request`

- `version`: integer, 1
- `requestId`: string, UUID
- `feature`: links | media
- `action`: string (links: offer, or open to a Mac that advertises links_open_draft1; media: toggle | pause | next | previous | seek | volume)
- `value`: string (links: http(s) URL, at most 4,096 bytes; seek 0 to 604800; volume 0 to 100)
- `sequence`: integer, 1 to 2^53-1, per feature high-water mark

Answered by `quick.result`.

Edition extension (links_open_draft1): Send to device sends links action open. The Mac opens the link at once only when its own Open links from other devices right away setting is on (on when unset, explicit off preserved), at most one explicit link per phone every 3 seconds; otherwise it replaces the parked link in the menu bar.

`quick.result`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `feature`: string, echoes the request
- `accepted`: boolean
- `opened`: edition extension (links_open_draft1): boolean, true when the Mac opened the link right away; older phones ignore it
- `reason`: optional string: rate_limited | browser_failed | links_disabled; explains a declined link

#### `media.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `media.state` | upstream-v1 | extension | mac-to-phone | media | yes | messageId | 32,768 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `media.list` | edition-draft | extension | mac-to-phone | files_browse_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `media.page` | edition-draft | extension | phone-to-mac | files_browse_draft1 | yes | messageId | 32,768 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `media.thumbnails` | edition-draft | extension | mac-to-phone | files_browse_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `media.thumbnails_batch` | edition-draft | extension | phone-to-mac | files_browse_draft1 | yes | messageId | 45,056 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `media.preview` | edition-draft | extension | mac-to-phone | files_browse_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `media.preview_part` | edition-draft | extension | phone-to-mac | files_browse_draft1 | yes | messageId | 45,056 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `media.range` | edition-draft | extension | mac-to-phone | files_browse_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `media.range_part` | edition-draft | extension | phone-to-mac | files_browse_draft1 | yes | messageId | 45,056 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `media.cancel` | edition-draft | extension | mac-to-phone | files_browse_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |

`media.state`

- `version`: integer, 1
- `player`: string, the player's name, at most 64 chars
- `title`: string, at most 256 chars
- `artist`: string, at most 256 chars
- `playing`: boolean
- `position`: integer, 0 to 604800
- `duration`: integer, 0 to 604800
- `volume`: integer, 0 to 100
- `detail`: string, bounded
- `controls`: optional array of toggle | pause | next | previous | seek | volume (absent: all)
- `artwork`: string, optional base64 JPEG, at most 16 KiB, at most 128x128

`media.list`

- `version`: integer, 1
- `requestId`: string, UUID
- `kind`: media (photos and videos, newest first) | files (recent documents in indexed places) | recent (both)
- `cursor`: string or null, opaque
- `limit`: integer, 1 to 200, default 100

Answered by `media.page`, `places.error`.

Browse lane.

`media.page`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `kind`: string, echoes the request
- `items`: array of {ref, name, size, modified (Unix ms), mimeType, width, height, durationMs (null when unknown), thumb (boolean), location (display path, at most 128 characters), taken (Unix ms the gallery sorts by: date taken, else added; optional, for day headers)}
- `nextCursor`: string or null
- `access`: full | partial | none (photo and video access; none returns no media items)
- `indexing`: boolean, the document index is refreshing

Askers cache by device ID, ref, modified and size: the same four always mean the same bytes.

`media.thumbnails`

- `version`: integer, 1
- `requestId`: string, UUID
- `items`: array of 1 to 64 {key (1 to 64 of [A-Za-z0-9_-], chosen by the asker), ref}
- `size`: integer, longest edge 64 to 512, default 256
- `replaces`: string, optional, requestId of an earlier media request it cancels

Answered by `media.thumbnails_batch`, `places.error`.

Media lane: 4 active and 60 per 10 s, else busy. Answers are low priority: sent only while no file chunk, acknowledgement or control message waits.

`media.thumbnails_batch`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `thumbs`: array of {key, mimeType (image/webp from Android 11, else image/jpeg), width, height, tint (#rrggbb average colour), data (base64, at most 24 KiB decoded)}
- `missing`: array of keys without a thumbnail
- `done`: boolean, true on the last batch

In the order they are ready (made in the order asked, visible items first); askers match thumbnails by key. As many as fit in each batch. 45,056 bytes of plaintext keep the frame under the 65,536-byte limit after AES-GCM and base64.

`media.preview`

- `version`: integer, 1
- `requestId`: string, UUID
- `ref`: ref
- `size`: integer, longest edge 512 to 2048
- `replaces`: string, optional

Answered by `media.preview_part`, `places.error`.

Media lane. Videos answer with the poster frame. Errors not_found, unsupported.

`media.preview_part`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `index`: integer, from 0
- `count`: integer, parts in all
- `mimeType`: string
- `width`: integer
- `height`: integer
- `tint`: string, #rrggbb
- `data`: string, base64, at most 32 KiB decoded per part

Consecutive parts; the whole preview is at most 1 MiB.

`media.range`

- `version`: integer, 1
- `requestId`: string, UUID
- `ref`: ref to a file, not a folder
- `offset`: integer, >= 0
- `length`: integer, 1 to 4 MiB
- `replaces`: string, optional

Answered by `media.range_part`, `places.error`.

Media lane. Ranges are previews (hover prefetch, streamed playback) and carry no hash; a saved copy always goes through places.download.

`media.range_part`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `offset`: integer, of this part
- `fileSize`: integer, the whole file
- `modified`: integer, Unix ms, the whole file
- `data`: string, base64, at most 32 KiB decoded
- `last`: boolean, end of the range or of the file

`media.cancel`

- `version`: integer, 1
- `requestId`: string, the media request to cancel

Not answered. Parts already on the wire may still arrive and are dropped by the asker.

#### `battery.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `battery.update` | upstream-v1 | core | either | battery | yes | messageId | frame | sessionId, messageId, nonce, ciphertext | android, macos, cli, client |

`battery.update`

- `level`: integer, 0 to 100
- `isCharging`: boolean

#### `find.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `find.start` | upstream-v1 | core | either | find_device | yes | messageId | frame | sessionId, messageId, nonce, ciphertext | android, macos, cli, client |
| `find.stop` | upstream-v1 | core | either | find_device | yes | messageId | frame | sessionId, messageId, nonce, ciphertext | android, macos, cli, client |
| `find.started` | upstream-v1 | core | either | find_device | yes | messageId | frame | sessionId, messageId, nonce, ciphertext | android, macos, cli, client |
| `find.stopped` | upstream-v1 | core | either | find_device | yes | messageId | frame | sessionId, messageId, nonce, ciphertext | android, macos, cli, client |

`find.start`

- `alertId`: string, opaque

Answered by `find.started`, `find.stopped`.

`find.stop`

- `alertId`: string, opaque

Answered by `find.stopped`.

`find.started`

- `alertId`: string, opaque

`find.stopped`

- `alertId`: string, opaque

#### `ping.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `ping.request` | upstream-v1 | extension | either | ping | yes | messageId | frame | sessionId, messageId, nonce, ciphertext | android, macos, cli, client |
| `ping.ack` | upstream-v1 | extension | either | ping | no | none | frame | sessionId, messageId | android, macos, cli, client |

`ping.request`

- `version`: integer, 1

Answered by `ping.ack`.

`ping.ack`

messageId is the request's ID. Senders time out after five seconds.

#### `calls.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `calls.request` | upstream-v1 | extension | mac-to-phone | calls | yes | messageId | frame | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `calls.started` | upstream-v1 | extension | phone-to-mac | calls | no | none | frame | sessionId, messageId | android, macos, client |
| `calls.confirmation_required` | upstream-v1 | extension | phone-to-mac | calls | no | none | frame | sessionId, messageId | android, macos, client |
| `calls.rejected` | upstream-v1 | extension | phone-to-mac | calls | no | none | frame | sessionId, messageId | android, macos, client |
| `calls.quiet_state` | edition-draft | draft | either | call_quiet_draft1 | yes | messageId | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `calls.quiet_result` | edition-draft | draft | either | call_quiet_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos |

`calls.request`

- `number`: string, 3 to 15 digits with optional leading +; spaces, parentheses, dots and hyphens are removed

Answered by `calls.started`, `calls.confirmation_required`, `calls.rejected`.

At most one request every three seconds.

`calls.quiet_state`

- `version`: integer, 1
- `revision`: integer, 1..2147483647; monotonic within the authenticated session
- `calls`: 0..16 distinct opaque ASCII IDs, [A-Za-z0-9_-]{1,64}; empty with uncertain false is explicit end
- `uncertain`: boolean; a previously advertised active local source was lost without verified end; clears only after that source is freshly observed

Answered by `calls.quiet_result`.

Exactly these keys; no origin or caller/media content. Source identity comes from the authenticated session. Equal revisions renew only identical sets and uncertainty; older revisions ignored. Active or uncertain snapshots renew every 25 s and expire after 75 s monotonic time. Uncertainty prevents autoplay when the last known call disappears. Expiry/revoke/session loss releases owned sound without autoplay; normal last-call end follows local restoration choice. Requires both feature maps and local per-device permission; no transitive forwarding.

`calls.quiet_result`

- `version`: integer, 1
- `revision`: integer, 1..2147483647; echoes the current source revision
- `paused`: integer, 0..64 observed owned pauses
- `muted`: integer, 0..64 observed owned mutes
- `limited`: integer, 0..64 limited or unsupported targets
- `issues`: 0..16 unique fixed reason keys; no content metadata; docs/call-media.md

Exactly these keys. Reports observed local results and capability limits, not success inferred from delivery. Match authenticated current peer/session and the latest sent revision; coalesce unchanged results. Policy/restoration are local settings and never supplied by a remote peer.

#### `input.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `input.session.start` | edition-draft | extension | controller-to-host | remote_input_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `input.session.started` | edition-draft | extension | host-to-controller | remote_input_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `input.session.heartbeat` | edition-draft | extension | controller-to-host | remote_input_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `input.session.stop` | edition-draft | extension | either | remote_input_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `input.pointer` | edition-draft | extension | controller-to-host | remote_input_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `input.button` | edition-draft | extension | controller-to-host | remote_input_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `input.scroll` | edition-draft | extension | controller-to-host | remote_input_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `input.drag` | edition-draft | extension | controller-to-host | remote_input_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `input.text` | edition-draft | extension | controller-to-host | remote_input_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `input.key` | edition-draft | extension | controller-to-host | remote_input_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `input.edit` | edition-draft | draft | controller-to-host | remote_edit_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `input.present` | edition-draft | extension | controller-to-host | remote_input_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos |

`input.session.start`

- `version`: integer, 1
- `inputSessionId`: string, UUID, used once
- `sequence`: integer, 1 to 2^53-1
- `mode`: touchpad | presentation

Answered by `input.session.started`, `input.session.stop`.

A phone that receives it answers input.session.stop, reason unsupported.

`input.session.started`

- `version`: integer, 1
- `inputSessionId`: string
- `sequence`: integer
- `heartbeatSeconds`: integer, 2
- `idleSeconds`: integer, 6
- `limits`: {motion: 120, discrete: 20, text: 256}

`input.session.heartbeat`

- `version`: integer, 1
- `inputSessionId`: string
- `sequence`: integer

`input.session.stop`

- `version`: integer, 1
- `inputSessionId`: string
- `sequence`: integer
- `reason`: user | left_screen | screen_off | local_stop | timeout | disabled | permission_required | busy | invalid | unsupported

`input.pointer`

- `version`: integer, 1
- `inputSessionId`: string
- `sequence`: integer
- `dx`: integer, -512 to 512
- `dy`: integer, -512 to 512, not both 0

`input.button`

- `version`: integer, 1
- `inputSessionId`: string
- `sequence`: integer
- `button`: left | right | middle
- `action`: down | up

`input.scroll`

- `version`: integer, 1
- `inputSessionId`: string
- `sequence`: integer
- `dx`: integer
- `dy`: integer, not both 0
- `unit`: pixel (-1,000 to 1,000) | line (-10 to 10)

`input.drag`

- `version`: integer, 1
- `inputSessionId`: string
- `sequence`: integer
- `phase`: start | move | end
- `dx`: integer with move, pointer bounds
- `dy`: integer with move, pointer bounds

`input.text`

- `version`: integer, 1
- `inputSessionId`: string
- `sequence`: integer
- `text`: string, 1 to 256 scalars, at most 1,024 UTF-8 bytes, no Cc characters; never logged

`input.key`

- `version`: integer, 1
- `inputSessionId`: string
- `sequence`: integer
- `key`: left | right | up | down | return | escape | tab | space | backspace | page_up | page_down | home | end | f5 | previous_app
- `modifiers`: optional: [] or ["shift"] (not with previous_app)

`input.edit`

- `version`: integer, 1
- `inputSessionId`: string
- `sequence`: integer
- `action`: copy | paste

Copy or Paste in the host's frontmost app; the host picks the keys (macOS Command-C and Command-V). A message of its own because input.key is frozen. Only to a host whose latest map shows remote_edit_draft1; anything else than the two actions is dropped.

`input.present`

- `version`: integer, 1
- `inputSessionId`: string
- `sequence`: integer
- `action`: next | previous | start | end | black | laser_on | laser_move | laser_off
- `x`: integer 0 to 10,000 with laser_on and laser_move
- `y`: integer 0 to 10,000 with laser_on and laser_move

#### `actions.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `actions.catalog` | edition-draft | extension | mac-to-phone | mac_actions_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `actions.run` | edition-draft | extension | phone-to-mac | mac_actions_draft1 | yes | sequence | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `actions.result` | edition-draft | extension | mac-to-phone | mac_actions_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos |

`actions.catalog`

- `version`: integer, 1
- `actions`: array of at most 64 {id, title, blocked?}. id: lock | sleep | screensaver | volume_up | volume_down | volume_mute | volume_set | app:<bundle id, [A-Za-z0-9.-], 1 to 155> | shortcut:<lowercase UUID>. title: 1 to 64 characters, no control characters, required for app: and shortcut: (phones show their own titles for the fixed ids). blocked: only permission_required (Lock without Accessibility)
- `volume`: optional {level: integer 0 to 100, muted: boolean}, while volume is allowed and the output has a settable volume

What this phone may run now; it replaces the previous list. Sent after each features.update that shows the key on both sides, and whenever the list, a switch, the grant or a permission changes. The phone drops single entries with an unknown id, a missing or bad title or a repeated id, and the whole catalog for a wrong version or more than 64 entries.

`actions.run`

- `version`: integer, 1
- `requestId`: string, UUID
- `action`: string, an id from the latest catalog
- `sequence`: integer, 1 to 2^53-1, per session high-water mark, checked after the messageId window
- `value`: integer 0 to 100, with volume_set only

Answered by `actions.result`.

Only an identifier from the Mac's own list goes on the wire: no command, argument, Shortcut name or text. A run that fails the version, requestId or sequence check is dropped; anything else gets exactly one actions.result. Rate limits per phone: volume 10 at once then 5 a second, other actions 3 at once then one every 2 seconds. The phone waits 10 seconds for the result (70 for a Shortcut), then reports it not confirmed.

`actions.result`

- `version`: integer, 1
- `requestId`: string, echoes the run
- `action`: string, echoes the run
- `status`: done | refused
- `reason`: with refused: not_allowed | invalid | rate_limited | busy | permission_required | unavailable | failed; phones read anything else as failed
- `volume`: optional {level, muted}: the volume after a volume action

The Mac keeps a private audit log of every run and refusal (owner-only, 30 days, at most 500 entries, never the value).

#### `focus.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `focus.state` | edition-draft | extension | either | focus_sync_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, macos |

`focus.state`

- `version`: integer, 1
- `active`: boolean: the phone's Do Not Disturb (any interruption filter but all), or the Mac's Focus

Sent only while the sender's share switch is on and the peer's latest map shows the key: once after each features.update that shows it on both sides, then on every change. Applied only while the receiver's follow switch is on; a follower does not report the change it just made for 10 seconds, so two followers cannot loop.

#### `camera.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `camera.request` | edition-draft | extension | mac-to-phone | camera_draft1 | yes | messageId | 512 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `camera.status` | edition-draft | extension | phone-to-mac | camera_draft1 | yes | messageId | 512 B | sessionId, messageId, nonce, ciphertext | android, macos |

`camera.request`

- `version`: integer, 1
- `requestId`: string, UUID
- `mode`: photo

Answered by `camera.status`.

One open request per Mac, at most one every 3 seconds; it expires after 2 minutes. The phone opens the camera only when unlocked and after a tap. A malformed request is dropped without an answer.

`camera.status`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `status`: opened | locked | permission_required | cancelled | busy | disabled | sending | failed; the Mac drops an unknown status

The photo itself arrives as a files.offer carrying cameraRequestId.

#### `updates.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `updates.status` | edition-draft | extension | either | updates_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `updates.start` | edition-draft | extension | either | updates_draft1 | yes | messageId | 512 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `updates.result` | edition-draft | extension | either | updates_draft1 | yes | messageId | 512 B | sessionId, messageId, nonce, ciphertext | android, macos |

`updates.status`

- `version`: integer, 1
- `platform`: android | macos
- `edition`: string, 1 to 32 UTF-8 bytes, rr for this edition
- `app`: string, installed version name, 1 to 64 UTF-8 bytes
- `build`: integer, installed build number, 1 to 2^53-1
- `channel`: stable | beta | nightly
- `state`: current | checking | available | downloading | ready | installing | needs_user | failed | manual
- `target`: string, optional, the version on offer, 1 to 64 UTF-8 bytes (available, downloading, ready, installing, needs_user; failed when known)
- `targetBuild`: integer, optional, with target, 1 to 2^53-1
- `progress`: integer, optional, 0 to 100, with downloading
- `reason`: optional: with needs_user confirm | permission; with failed check | download | safety | installer | cancelled | not_applied | other; unknown reads as other
- `remoteStart`: boolean: Let paired devices start updates on this device is on and the updater can run
- `checkedAt`: integer, Unix ms of the last successful check, 0 for never
- `auto`: boolean, optional, default false: Update all devices automatically is on there and its updater can run
- `busy`: string, optional: what the person is doing there, so automatic updates wait: call | screen_share | remote_control | transfer | phone_files | setup; unknown reads as other (still busy)

Sent once after each features.update that shows the key on both sides, then on every change of a field other than progress, and while downloading at most once a second. A receiver drops a status with an unknown state, platform or channel, an auto that is not a boolean or a busy that is not a string. auto is written only when true, busy only when set.

`updates.start`

- `version`: integer, 1
- `requestId`: string, UUID
- `retry`: boolean, optional, default false: the person tapped Retry for this device
- `auto`: boolean, optional, default false: started automatically (nobody tapped Update all); the receiver names the device that started it
- `runId`: string, UUID, optional (mesh_draft1): the Update all this start belongs to, the same on every device it reaches; anything else reads as absent
- `forward`: boolean, optional, default false (mesh_draft1): the receiver may pass the run on once; read only with a runId

Outside the frozen v1 shape (gated by a draft key): `runId`, `forward`.

Answered by `updates.result`.

Update yourself now from your own channel. It names no version, URL, file or channel: the receiver checks its own feed and installs only a newer build through its own checks (Android SHA-256 and signer, Mac Sparkle EdDSA), so it can never downgrade. Accepted only from a paired device whose map shows the key, while the receiver's Let paired devices start updates switch is on; at most one start every 30 seconds and five an hour per device. A start with a wrong version or a requestId that is not a UUID is dropped; anything else gets exactly one updates.result. Without retry, a device whose last attempt did not apply refuses not_applied. With auto, a device whose person is busy (a call, a screen share, remote control, a transfer, a Phone files download, setup or pairing) refuses busy.

`updates.result`

- `version`: integer, 1
- `requestId`: string, echoes the start
- `status`: accepted | refused
- `reason`: with refused: disabled | rate_limited | manual | not_applied | busy (its updater cannot start now, or an automatic start found its person busy); senders read anything else as other

accepted also when an update was already running. Progress follows as updates.status.

#### `screen.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `screen.request` | edition-draft | draft | mac-to-phone | screen_draft1 | yes | messageId | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `screen.status` | edition-draft | draft | phone-to-mac | screen_draft1 | yes | messageId | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `screen.start` | edition-draft | draft | phone-to-mac | screen_draft1 | yes | sequence | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `screen.started` | edition-draft | draft | mac-to-phone | screen_draft1 | yes | sequence | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `screen.frame` | edition-draft | draft | phone-to-mac | screen_draft1 | yes | sequence | 32,808 B | sessionId, nonce, ciphertext | android, macos, client |
| `screen.ack` | edition-draft | draft | mac-to-phone | screen_draft1 | yes | sequence | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `screen.stats` | edition-draft | draft | phone-to-mac | screen_draft1 | yes | sequence | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `screen.stop` | edition-draft | draft | either | screen_draft1 | yes | sequence | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `screen.geometry` | edition-draft | draft | phone-to-mac | phone_control_draft1 | yes | sequence | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `screen.control` | edition-draft | draft | either | phone_control_draft1 | yes | sequence | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `screen.input` | edition-draft | draft | mac-to-phone | phone_control_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos, client |

`screen.request`

- `version`: integer, 1
- `requestId`: string, UUID

Answered by `screen.status`, `screen.start`.

Phone screen on the Mac. One open request per phone, at most one every 3 seconds; it expires after 2 minutes. The phone always needs a tap and Android's consent; it answers screen.status and, once the person confirms, screen.start with the requestId. A malformed request is dropped without an answer.

`screen.status`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `status`: waiting | declined | busy | disabled | failed; the Mac drops an unknown status
- `needs`: optional string, with waiting: accessibility | android_11 | unlock, why a Mac allowed without asking still waits for someone on the phone (Bridgey control is off, the phone is older than Android 11, or it is locked); the Mac ignores it with another status or an unknown value

`screen.start`

- `version`: integer, 1
- `streamId`: string, UUID chosen by the phone, used once
- `sequence`: integer, 1 to 2^53-1, the phone's stream sequence (1 here)
- `requestId`: optional string, UUID of the Mac's screen.request this answers
- `codec`: h264
- `width`: integer, even, 16 to 4096
- `height`: integer, even, 16 to 4096
- `fps`: integer, 1 to 60
- `bitrate`: integer, bits a second, 100000 to 50000000
- `control`: optional object, only to a Mac showing phone_control_draft1 when the phone has a control grant for it (a full-display share): stream and transport (contract counters 1 to 2^53-1), geometry (the contract Geometry, source = Android display ID + 1, width and height equal to the stream size), capabilities (the phone's contract Capabilities), allowed (boolean, control may be asked for now). A Mac without the key ignores it; a malformed one makes the stream view only
- `mode`: optional string, screenshots: nobody approved video on the phone, so the frames come from Android accessibility screenshots, about 3 a second (same H.264 frames, pacing and acks); absent means video, and the Mac reads any other value as video

Answered by `screen.started`, `screen.stop`.

The Mac refuses with screen.stop (disabled, invalid). It ignores a start whose streamId is one of the last 16 that ended.

`screen.started`

- `version`: integer, 1
- `streamId`: string
- `sequence`: integer, the Mac's stream sequence

The phone sends frames only after it and stops with timeout after 5 seconds without it.

`screen.frame`

- `(raw)`: 40-byte big-endian header (version 1, flags: bit 0 key frame, bit 1 starts with SPS and PPS, bit 2 last part; part 0 to 63; 16-byte stream ID; sequence 1 to 2^53-1; frame 1 to 2^32-1; capture time 0 to 2^63-1 microseconds) then 1 to 32768 bytes of H.264 Annex B

One part of one access unit; parts in order, part 0 starts with a start code, at most 64 parts. Not in the messageId window: the header sequence is the replay guard. An undecryptable or malformed frame is dropped and the session stays.

`screen.ack`

- `version`: integer, 1
- `streamId`: string
- `sequence`: integer
- `frame`: integer, 1 to 2^32-1, newest frame received completely and decoded
- `decodeMs`: integer, 0 to 60000
- `keyframe`: optional boolean, true asks for a key frame (at most one a second)

Paces the phone: at most 6 frames and max(64 KiB, 250 ms at the bit rate) unacknowledged.

`screen.stats`

- `version`: integer, 1
- `streamId`: string
- `sequence`: integer
- `latencyMs`: integer, 0 to 60000
- `rttMs`: integer, 0 to 60000
- `bitrate`: integer, 0 to 50000000
- `sentBitrate`: integer, 0 to 50000000
- `fps`: integer, 0 to 120
- `dropped`: integer, 0 to 1000

Once a second while streaming; shown in the Mac window.

`screen.stop`

- `version`: integer, 1
- `streamId`: string
- `sequence`: integer
- `reason`: user | closed | ended | screen_off | disabled | invalid | timeout | failed; an unknown reason reads as failed

Either side ends the stream. A Mac refusing a start sends it with the start's streamId and its own sequence 1.

`screen.geometry`

- `version`: integer, 1
- `streamId`: string
- `sequence`: integer, the phone's stream sequence
- `geometry`: object, the contract Geometry {generation 1 to 2^53-1 and higher than the last, source 1 to 2^53-1 and unchanged, kind display, width and height even, 16 to 32768, the new stream size}

Only in a control-capable stream (screen.start had control). The display rotated or resized: held fingers are lifted, input is refused until the Mac acknowledges the new generation with geometry_ack. Needs screen_draft1 too.

`screen.control`

- `version`: integer, 1
- `streamId`: string
- `sequence`: integer, the sender's stream sequence
- `action`: Mac: begin | end
- `capabilities`: object, with begin: the Mac's contract Capabilities (v 1; missing flags false, unknown flags ignored, another v rejected)
- `state`: phone: waiting | active | ended | refused | available
- `session`: integer, 1 to 2^53-1, with active
- `input`: object {pointer, touch, keys, text, navigation}, the negotiated input, with active
- `reason`: string, with ended or refused: user | local_stop | declined | disabled | permission | locked | focus | timeout | rate | invalid | source_changed | failed; an unknown reason reads as failed
- `allowed`: boolean, with available: control may be asked for now (the accessibility service is on)

Control during a control-capable stream; ending control leaves the stream running. waiting: Ask each time shows its prompt on the phone (60 seconds). Needs screen_draft1 too.

`screen.input`

- `(contract)`: the input packet of bridgey-screen-control-draft1 (rust/proto/test-vectors/screen-control-v1.json): v 1, session (from active), transport and stream (from the control object of screen.start), connection (16 bytes, HMAC-SHA256 of the session key over "bridgey-screen-control-connection-v1" 0x00 sessionId, first 16), geometry, seq, input {op: geometry_ack | pointer | button | scroll | key | text | navigate | touch | heartbeat | stop}

Not in the messageId window: the contract seq is the replay guard, checked by the phone's HostSession with its own authority. Unknown fields or operations are rejected. Needs screen_draft1 too.

#### `display.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `display.request` | edition-draft | draft | viewer-to-source | screen_control_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `display.status` | edition-draft | draft | source-to-viewer | screen_control_draft1 | yes | messageId | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `display.start` | edition-draft | draft | source-to-viewer | screen_control_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `display.started` | edition-draft | draft | viewer-to-source | screen_control_draft1 | yes | sequence | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `display.frame` | edition-draft | draft | source-to-viewer | screen_control_draft1 | yes | sequence | 32,808 B | sessionId, nonce, ciphertext | android, macos, client |
| `display.ack` | edition-draft | draft | viewer-to-source | screen_control_draft1 | yes | sequence | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `display.stats` | edition-draft | draft | source-to-viewer | screen_control_draft1 | yes | sequence | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `display.geometry` | edition-draft | draft | source-to-viewer | screen_control_draft1 | yes | sequence | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `display.control` | edition-draft | draft | either | screen_control_draft1 | yes | sequence | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `display.input` | edition-draft | draft | viewer-to-source | screen_control_draft1 | yes | sequence | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `display.stop` | edition-draft | draft | either | screen_control_draft1 | yes | sequence | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |

`display.request`

- `version`: integer, 1
- `requestId`: string, UUID
- `capabilities`: object, the contract Capabilities (v 1; screenSource, screenViewer, fullDisplaySource, h264Encode, h264Decode, inputHost, inputController, captureRequiresPrompt, captureRestoreSupported); missing flags false, unknown flags ignored, another v rejected

Answered by `display.status`, `display.start`.

See screen on the phone. One open request per viewer, at most one every 3 seconds; it expires after 2 minutes. The source answers display.status, then display.start once allowed (Ask each time: the person allows it on the source; Allow without asking: at once). A request from a device whose stream runs ends that stream first. A malformed request is dropped without an answer.

`display.status`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `status`: waiting | declined | busy | disabled | permission | locked | failed; the viewer drops an unknown status

permission: the OS does not allow capture (macOS Screen Recording); the source never asks the OS for it because of a request.

`display.start`

- `version`: integer, 1
- `streamId`: string, UUID chosen by the source, used once
- `sequence`: integer, 1 (the source's first)
- `requestId`: string, UUID of the request it answers
- `codec`: h264
- `fps`: integer, 1 to 60
- `bitrate`: integer, 100000 to 50000000
- `stream`: integer, 1 to 2^53-1, the contract stream counter
- `transport`: integer, 1 to 2^53-1, the source's generation for this session
- `geometry`: object, the contract Geometry {generation 1 to 2^53-1, source 1 to 2^53-1, kind display, width and height even, 16 to 32768, at most 67108864 pixels}
- `capabilities`: object, the contract Capabilities (v 1; screenSource, screenViewer, fullDisplaySource, h264Encode, h264Decode, inputHost, inputController, captureRequiresPrompt, captureRestoreSupported); missing flags false, unknown flags ignored, another v rejected
- `control`: boolean, control may be asked for now
- `displayName`: optional string, at most 64 UTF-8 bytes

Answered by `display.started`, `display.stop`.

Its first frame is a key frame with SPS and PPS. The viewer ignores a start whose streamId is one of the last 16 that ended, and refuses an invalid one with display.stop invalid.

`display.started`

- `version`: integer, 1
- `streamId`: string
- `sequence`: integer, the viewer's stream sequence (1 here)

The source gives up after 5 seconds without it (display.stop timeout).

`display.frame`

- `(raw)`: the screen.frame plaintext: 40-byte big-endian header (version 1, flags: bit 0 key frame, bit 1 starts with SPS and PPS, bit 2 last part; part 0 to 63; 16-byte stream ID; sequence 1 to 2^53-1; frame 1 to 2^32-1; capture time 0 to 2^63-1 microseconds) then 1 to 32768 bytes of H.264 Annex B

Paced by display.ack exactly as screen.frame is by screen.ack. Not in the messageId window: the header sequence is the replay guard. An undecryptable or malformed frame is dropped and the session stays.

`display.ack`

- `version`: integer, 1
- `streamId`: string
- `sequence`: integer
- `frame`: integer, 1 to 2^32-1, newest frame received completely
- `decodeMs`: integer, 0 to 60000
- `keyframe`: optional boolean, true asks for a key frame (at most one a second)

The source keeps at most 6 frames and max(64 KiB, 250 ms at the bit rate) unacknowledged.

`display.stats`

- `version`: integer, 1
- `streamId`: string
- `sequence`: integer
- `latencyMs`: integer, 0 to 60000
- `rttMs`: integer, 0 to 60000
- `bitrate`: integer, 0 to 50000000
- `sentBitrate`: integer, 0 to 50000000
- `fps`: integer, 0 to 120
- `dropped`: integer, 0 to 1000

Once a second while streaming; also keeps a still screen's stream alive.

`display.geometry`

- `version`: integer, 1
- `streamId`: string
- `sequence`: integer
- `geometry`: object, the contract Geometry {generation 1 to 2^53-1, source 1 to 2^53-1, kind display, width and height even, 16 to 32768, at most 67108864 pixels}; a higher generation, the same source

The shared display changed size or scale. Held input is released on the source and input waits for a geometry_ack of the new generation.

`display.control`

- `version`: integer, 1
- `streamId`: string
- `sequence`: integer
- `action`: viewer: begin | end
- `state`: source: active | ended | refused
- `session`: integer, 1 to 2^53-1, with active
- `input`: object {pointer, touch, keys, text, navigation}, the negotiated input, with active
- `reason`: string, with ended or refused: user | local_stop | disabled | permission | locked | busy | focus | timeout | rate | invalid | source_changed | failed; an unknown reason reads as failed

Control during a stream; ending control leaves the stream running.

`display.input`

- `(contract)`: the input packet of bridgey-screen-control-draft1 (rust/proto/test-vectors/screen-control-v1.json): v 1, session, transport, connection (16 bytes, HMAC-SHA256 of the session key over "bridgey-screen-control-connection-v1" 0x00 sessionId, first 16), stream, geometry, seq, input {op: geometry_ack | pointer | button | scroll | key | text | navigate | touch | heartbeat | stop}

Not in the messageId window: the contract seq is the replay guard, checked by the source's HostSession with its own authority. Unknown fields or operations are rejected.

`display.stop`

- `version`: integer, 1
- `streamId`: string
- `sequence`: integer
- `reason`: user | left_screen | screen_off | local_stop | disabled | permission | locked | source_changed | invalid | timeout | failed; an unknown reason reads as failed

Ends the stream and any control with it. A viewer refusing a start sends it with the start's streamId and its own sequence 1.

#### `sms.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `sms.status` | edition-draft | extension | phone-to-mac | sms_draft1 | yes | messageId | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.changed` | edition-draft | extension | phone-to-mac | sms_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.threads` | edition-draft | extension | mac-to-phone | sms_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.threads_page` | edition-draft | extension | phone-to-mac | sms_draft1 | yes | messageId | 40,960 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.messages` | edition-draft | extension | mac-to-phone | sms_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.messages_page` | edition-draft | extension | phone-to-mac | sms_draft1 | yes | messageId | 40,960 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.sync` | edition-draft | extension | mac-to-phone | sms_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.sync_page` | edition-draft | extension | phone-to-mac | sms_draft1 | yes | messageId | 40,960 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.send` | edition-draft | extension | mac-to-phone | sms_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.send_status` | edition-draft | extension | phone-to-mac | sms_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.attachment` | edition-draft | extension | mac-to-phone | sms_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.attachment_data` | edition-draft | extension | phone-to-mac | sms_draft1 | yes | messageId | 40,960 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.contacts` | edition-draft | extension | mac-to-phone | sms_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.contacts_result` | edition-draft | extension | phone-to-mac | sms_draft1 | yes | messageId | 16,384 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.mark_read` | edition-draft | extension | mac-to-phone | sms_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.mark_read_result` | edition-draft | extension | phone-to-mac | sms_draft1 | yes | messageId | 4,096 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.blocked_numbers` | edition-draft | extension | mac-to-phone | sms_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `sms.blocked_numbers_result` | edition-draft | extension | phone-to-mac | sms_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |

`sms.status`

- `version`: integer, 1
- `read`: boolean, READ_SMS allowed
- `send`: boolean, SEND_SMS allowed
- `contacts`: boolean, READ_CONTACTS allowed
- `sims`: array of at most 4 {subId (integer), slot (0 to 3), label (at most 64)}; empty when the phone cannot list them; an invalid entry is dropped
- `cursor`: {sms, mms}: integers, the newest _id in each SMS provider table

Sent after each features.update that shows the key on both sides, and when a permission or the SIM list changes.

`sms.changed`

- `version`: integer, 1
- `cursor`: {sms, mms}: integers, the newest _id in each SMS provider table

The SMS provider changed (a ContentObserver, only while a Mac shows the key), at most one every 2 seconds. The Mac asks sms.sync when the cursor is ahead of its own and refreshes an open conversation.

`sms.threads`

- `version`: integer, 1
- `requestId`: string, UUID
- `before`: integer, optional, Unix ms, exclusive (absent: the newest)
- `limit`: integer, 1 to 50

Answered by `sms.threads_page`.

`sms.threads_page`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `threads`: array, newest first, of {threadId, participants (1 to 10 {address (at most 64), name (optional, at most 128)}), snippet (at most 160), date (Unix ms), unread (integer), subId (optional)}
- `more`: boolean
- `error`: optional: disabled | permission (threads is then empty)

The phone stops adding entries before the plaintext limit and sets more.

`sms.messages`

- `version`: integer, 1
- `requestId`: string, UUID
- `threadId`: integer, at least 1
- `before`: optional {date (Unix ms), id}, exclusive, ordered by date then id (absent: the newest)
- `limit`: integer, 1 to 100

Answered by `sms.messages_page`.

`sms.messages_page`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `threadId`: integer
- `messages`: array, newest first, of {id (s<n> or m<n>, at most 24), threadId, direction: in | out, status: received | pending | sent | delivered | failed (an unknown status reads as received or sent), date (Unix ms), address (at most 64; the other side, empty for an outgoing MMS), body (at most 4,000 UTF-16 units), truncated (optional boolean), subId (optional integer), read (optional boolean, default true), parts (optional, at most 8 images {partId (p<n>), mimeType image/*, size?})}; an invalid message is dropped
- `more`: boolean
- `error`: optional: disabled | permission | not_found

`sms.sync`

- `version`: integer, 1
- `requestId`: string, UUID
- `since`: {sms, mms}: integers, the newest _id in each SMS provider table, from the Mac's cache
- `limit`: integer, 1 to 200

Answered by `sms.sync_page`.

`sms.sync_page`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `messages`: array of messages newer than since (any order; the Mac sorts), as in sms.messages_page
- `cursor`: {sms, mms}: integers, the newest _id in each SMS provider table: where the next sms.sync starts
- `more`: boolean
- `reset`: boolean: since is ahead of the phone or over 1,000 messages behind; the Mac drops its cache and loads the threads again
- `error`: optional: disabled | permission

Each table is read in _id order, so the cursor never skips a message.

`sms.send`

- `version`: integer, 1
- `requestId`: string, UUID
- `body`: string, 1 to 2,000 UTF-16 units, not only spaces
- `threadId`: integer, one of threadId, address and notificationId
- `address`: string, a phone number: + and 2 to 20 digits once spaces, dashes, dots and brackets are removed
- `notificationId`: string, at most 512: answers an SMS notification that carried smsReply
- `subId`: integer, optional: the SIM to send from (default: the thread's last SIM, else the phone's default)

Answered by `sms.send_status`.

One recipient only: a conversation with several people is refused (group). Emergency numbers are refused (invalid). At most one per second and 30 in 10 minutes per Mac. Bridgey never becomes the default SMS app; Android writes the sent message to the SMS provider. A reply to a notification goes through the messaging app's own reply when it has one, unless the phone's Send replies as SMS is on.

`sms.send_status`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `status`: sending | sent | delivered | failed | refused; the Mac drops an unknown status
- `reason`: with failed or refused: disabled | permission | invalid | group | no_sim | rate_limited | not_found | radio_off | no_service | failed (an unknown or missing reason reads as failed)
- `via`: optional: sms (SmsManager) | app (the messaging app's reply)

Several per request: sending, then sent or failed, then delivered when the network reports it.

`sms.attachment`

- `version`: integer, 1
- `requestId`: string, UUID
- `partId`: string, p<n>

Answered by `sms.attachment_data`.

Read-only MMS images. At most 4 open requests per Mac.

`sms.attachment_data`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `partId`: string
- `mimeType`: image/jpeg
- `width`: integer
- `height`: integer
- `data`: string, base64 JPEG of at most 28,672 bytes, scaled down on the phone
- `error`: optional: not_found | unsupported | permission (no image fields)

The Mac keeps images in memory only.

`sms.contacts`

- `version`: integer, 1
- `requestId`: string, UUID
- `query`: string, 1 to 64 UTF-16 units

Answered by `sms.contacts_result`.

`sms.contacts_result`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `contacts`: array of at most 20 {name (at most 128), address (at most 64), label (optional, at most 32)}
- `error`: optional: permission (contacts is then empty)

`sms.mark_read`

- `version`: integer, 1
- `requestId`: string, UUID
- `threadIds`: array of 1 to 50 integers, each at least 1 (repeats count once)

Answered by `sms.mark_read_result`.

Read on the Mac: the phone runs the messaging app's own Mark as read (Notification.Action SEMANTIC_ACTION_MARK_AS_READ) on each notification it still shows for those conversations. Bridgey never writes to the SMS provider; a conversation without a notification stays unread on the phone.

`sms.mark_read_result`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `results`: array of at most 50 {threadId (integer), result: marked | not_shown | no_action | failed (an unknown result reads as failed)}; an invalid entry is dropped
- `error`: optional: disabled (results is then empty)

`sms.blocked_numbers`

- `version`: integer, 1
- `requestId`: string, UUID
- `address`: string, optional, the number to block as in sms.send (shown to the person, never written by Bridgey)

Answered by `sms.blocked_numbers_result`.

Opens Android's own Blocked numbers screen (TelecomManager.createManageBlockedNumbersIntent): at once when Bridgey is in front, otherwise through a Bridgey notification the person taps. Only the default dialer or SMS app may write the blocked list, so the person adds the number there.

`sms.blocked_numbers_result`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `result`: opened | notified | unavailable (an unknown result reads as unavailable)

#### `connect.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `connect.setup` | edition-draft | extension | either | connect_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, macos, cli, client |
| `connect.setup.ack` | edition-draft | extension | either | connect_draft1 | yes | messageId | 64 B | sessionId, messageId, nonce, ciphertext | android, macos, cli, client |
| `connect.addresses` | edition-draft | extension | either | connect_draft1 | yes | messageId | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos, cli, client |
| `connect.offer` | designed | draft | either | connect_draft1 | yes | messageId | 4,096 B | sessionId, messageId, nonce, ciphertext | not yet |
| `connect.answer` | designed | draft | either | connect_draft1 | yes | messageId | 4,096 B | sessionId, messageId, nonce, ciphertext | not yet |
| `connect.candidates` | designed | draft | either | connect_draft1 | yes | messageId | 4,096 B | sessionId, messageId, nonce, ciphertext | not yet |
| `connect.restart` | designed | draft | either | connect_draft1 | yes | messageId | 512 B | sessionId, messageId, nonce, ciphertext | not yet |
| `connect.bye` | designed | draft | either | connect_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | not yet |
| `connect.route` | designed | draft | either | connect_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | not yet |

`connect.setup`

- `version`: integer, 1
- `contribution`: string, base64 of 32 random bytes
- `rotate`: optional boolean (Reset away-from-home identity); missing means false

Answered by `connect.setup`, `connect.setup.ack`.

Creates the pair secret: each side sends its contribution once per exchange (a side that receives one first answers with its own), then pairSecret = HKDF-SHA256(cLow || cHigh, salt bridgey-pair-secret-v1, info idLow 0x00 idHigh, 32). Started by the lower device ID when its pair check differs from the peer's connect.addresses. A malformed payload is dropped and the session stays.

`connect.setup.ack`

- `version`: integer, 1

Informational: the sender holds the new pair secret.

`connect.addresses`

- `version`: integer, 1
- `port`: integer 1 to 65535, the sender's UDP port
- `addrs`: array of at most 16 {a: IP address string, kind: lan | vpn | public6, vpn?: tailscale | other}; entries with an unknown kind or an unusable address are skipped
- `pairCheck`: optional string, base64url of HMAC-SHA256(pairSecret, bridgey-pair-check-v1)[0..8]; absent without a pair secret

Sent after every features.update that shows the key on both sides and whenever the sender's addresses change. The receiver keeps at most 16 per peer (30 days) and dials them over QUIC when the peer is away. The pair check never reveals the secret.

`connect.offer`

- `version`: integer, 1
- `sid`: string, base64url 16 bytes
- `ufrag`: 8 characters
- `pwd`: 24 characters
- `cands`: at most 24 candidates
- `cert`: certSha256

In-band ICE (spec 4.4). Phase 1 signals ICE through the control service only.

`connect.answer`

- `version`: integer, 1
- `sid`: as connect.offer
- `ufrag`: 8 characters
- `pwd`: 24 characters
- `cands`: at most 24 candidates
- `cert`: certSha256

`connect.candidates`

- `sid`: string
- `cands`: at most 24 candidates
- `done`: boolean

`connect.restart`

- `sid`: string
- `ufrag`: 8 characters
- `pwd`: 24 characters
- `reason`: network_change | path_failed | relay_switch

`connect.bye`

- `sid`: string
- `reason`: string

`connect.route`

- `version`: integer, 1
- `route`: lan | vpn | direct | relay
- `relay`: optional relay ID
- `rttMs`: integer

Informational. Phase 1 shows each side's own route from its core instead.

#### `speed.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `speed.start` | edition-draft | extension | either | files_fast_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `speed.ready` | edition-draft | extension | either | files_fast_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `speed.ping` | edition-draft | extension | either | files_fast_draft1 | no | none | frame | sessionId, transferId, sequence | android, macos |
| `speed.pong` | edition-draft | extension | either | files_fast_draft1 | no | none | frame | sessionId, transferId, sequence | android, macos |
| `speed.ack` | edition-draft | extension | either | files_fast_draft1 | no | none | frame | sessionId, transferId, sequence | android, macos |
| `speed.turn` | edition-draft | extension | either | files_fast_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `speed.done` | edition-draft | extension | either | files_fast_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `speed.result` | edition-draft | extension | either | files_fast_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `speed.cancel` | edition-draft | extension | either | files_fast_draft1 | no | none | frame | sessionId, transferId | android, macos |

`speed.start`

- `version`: integer, 1
- `testId`: string, UUID
- `seconds`: integer, 2 to 15, how long each side sends
- `link`: object: platform (string, 1 to 16 bytes), network (wifi | ethernet | hotspot | other), optional band (2.4 | 5 | 6), linkMbps (1 to 100000), standard (4 to 7), widthMhz (20 to 320), lockHeld and screenOn (booleans, phones)

Answered by `speed.ready`.

Speed test from the side that runs it. One test at a time per device; the other side answers within 5 seconds. Then ten speed.ping, then this side sends speed.data for `seconds`, then speed.turn, then the other side sends for `seconds` and answers speed.done.

`speed.ready`

- `version`: integer, 1
- `testId`: string, UUID
- `status`: ready | busy | disabled
- `link`: object, as in speed.start, with ready

`speed.ping`

Answered by `speed.pong`.

transferId is the test ID, sequence 1 to 10. Answered at once with speed.pong carrying the same fields; the round trip shown is their median.

`speed.ack`

Acknowledges the speed.data binary frame with that test ID and sequence (cumulative). The sender paces on these exactly as on files.chunk.ack.

`speed.turn`

- `version`: integer, 1
- `testId`: string, UUID
- `bytesPerSecond`: integer, 0 to 10^12, what the side that started measured from its acknowledgements after the first second

The side that started has finished sending: the other side sends now.

`speed.done`

- `version`: integer, 1
- `testId`: string, UUID
- `bytesPerSecond`: integer, 0 to 10^12, what this side measured

Answered by `speed.result`.

`speed.result`

- `version`: integer, 1
- `testId`: string, UUID
- `forwardBytesPerSecond`: optional integer, from the side that started to the other
- `backBytesPerSecond`: optional integer, the other way
- `roundTripMs`: optional number, 0 to 60000, median idle round trip
- `loadedRoundTripMs`: optional number, 0 to 60000, round trip of the acknowledgements while sending

So both apps can show the whole result.

`speed.cancel`

Either side stops the test (transferId is the test ID): Stop, a stall of 5 seconds, or a failure.

#### `places.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `places.list` | edition-draft | extension | mac-to-phone | places_draft1 \| files_browse_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `places.listed` | edition-draft | extension | phone-to-mac | places_draft1 \| files_browse_draft1 | yes | messageId | 32,768 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `places.browse` | edition-draft | extension | mac-to-phone | places_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `places.children` | edition-draft | extension | phone-to-mac | places_draft1 | yes | messageId | 32,768 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `places.create_folder` | edition-draft | extension | mac-to-phone | places_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `places.folder_created` | edition-draft | extension | phone-to-mac | places_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `places.error` | edition-draft | extension | phone-to-mac | places_draft1 \| files_browse_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `places.files` | edition-draft | extension | mac-to-phone | files_browse_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `places.files_page` | edition-draft | extension | phone-to-mac | files_browse_draft1 | yes | messageId | 32,768 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `places.download` | edition-draft | extension | mac-to-phone | files_browse_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `places.download_started` | edition-draft | extension | phone-to-mac | files_browse_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |

`places.list`

- `version`: integer, 1
- `requestId`: string, UUID
- `purpose`: optional "browse" (files_browse_draft1): every place whatever the destination mode, plus writable, media and documents in the answer

Answered by `places.listed`, `places.error`.

`places.listed`

- `version`: integer, 1
- `requestId`: string
- `mode`: sender_picks | receiver_asks | fixed
- `places`: array of at most 17 {placeId, label (64), available, freeBytes}
- `fixedLabel`: string
- `defaultFreeBytes`: integer or null, free bytes where a send would land by default (every answer)
- `writable`: boolean, purpose browse only: "Allow other devices to change files here"
- `media`: purpose browse only: full | partial | none (photo and video access)
- `documents`: boolean, purpose browse only: at least one place is indexed for recent documents

`places.browse`

- `version`: integer, 1
- `requestId`: string
- `placeId`: string
- `path`: string, portable path
- `cursor`: string or null

Answered by `places.children`, `places.error`.

`places.children`

- `version`: integer, 1
- `requestId`: string
- `placeId`: string
- `path`: string
- `folders`: array of folder names, at most 500 per page
- `fileCount`: integer
- `folderCount`: integer
- `nextCursor`: string or null

`places.create_folder`

- `version`: integer, 1
- `requestId`: string
- `placeId`: string
- `path`: string
- `name`: string, portable name

Answered by `places.folder_created`, `places.error`.

`places.folder_created`

- `version`: integer, 1
- `requestId`: string
- `placeId`: string
- `path`: string
- `name`: string

`places.error`

- `version`: integer, 1
- `requestId`: string
- `code`: error code, see docs/protocol.md (browse adds read_only)

Also the failure answer to every browse request (places.files, media.*, places.download). Browse requests from a Mac whose files_browse_draft1 the phone did not advertise answer unsupported; over a lane budget, busy.

`places.files`

- `version`: integer, 1
- `requestId`: string, UUID
- `placeId`: string, default or a granted place
- `path`: string, existing path
- `cursor`: string or null, opaque, from the previous page
- `sort`: name (default) | modified | size | kind
- `descending`: boolean

Answered by `places.files_page`, `places.error`.

Browse lane: 4 in flight and 40 per 10 s, else busy; answered within 8 s. Served in every folder destination mode. Errors not_found, place_unavailable, policy.

`places.files_page`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `placeId`: string
- `path`: string
- `entries`: array of at most 200 {name (one existing component, 1 to 255 bytes), dir (boolean), size (integer, null for folders), modified (Unix ms or null), mimeType (null for folders), thumb (boolean)}
- `folderCount`: integer
- `fileCount`: integer
- `nextCursor`: string or null
- `writable`: boolean

Folders first, then files, each in sort order (names case-insensitive, then exact). Hidden items and part files are neither listed nor counted.

`places.download`

- `version`: integer, 1
- `requestId`: string, UUID
- `items`: array of 1 to 100 refs ({placeId, path, name} or {mediaId}); a folder brings its subtree, hidden and system files skipped and counted

Answered by `places.download_started`, `places.error`.

Browse lane. The phone then sends folders.offer with into: true and downloadRequestId; the Mac accepts a download offer only when it asked for it. Errors not_found, place_unavailable, limit_exceeded, busy, policy.

`places.download_started`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `folderTransferId`: string, UUID of the folders.offer that follows
- `rootName`: string, portable name
- `fileCount`: integer
- `folderCount`: integer
- `totalSize`: integer, bytes

#### `folders.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `folders.offer` | edition-draft | extension | sender-to-receiver | folders_draft1 \| folders_receive_draft1 | yes | messageId | 8,192 B | sessionId, messageId, transferId, nonce, ciphertext | android, macos, client |
| `folders.manifest` | edition-draft | extension | sender-to-receiver | folders_draft1 \| folders_receive_draft1 | yes | messageId | 32,768 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `folders.waiting` | edition-draft | extension | receiver-to-sender | folders_draft1 \| folders_receive_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `folders.conflict` | edition-draft | extension | receiver-to-sender | folders_draft1 \| folders_receive_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `folders.resolve` | edition-draft | extension | sender-to-receiver | folders_draft1 \| folders_receive_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `folders.accept` | edition-draft | extension | receiver-to-sender | folders_draft1 \| folders_receive_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `folders.rejected` | edition-draft | extension | receiver-to-sender | folders_draft1 \| folders_receive_draft1 | yes | messageId | 8,192 B | sessionId, messageId, transferId, nonce?, ciphertext? | android, macos, client |
| `folders.entry_failed` | edition-draft | extension | receiver-to-sender | folders_draft1 \| folders_receive_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `folders.complete` | edition-draft | extension | sender-to-receiver | folders_draft1 \| folders_receive_draft1 | yes | messageId | 32,768 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `folders.result` | edition-draft | extension | receiver-to-sender | folders_draft1 \| folders_receive_draft1 | yes | messageId | 32,768 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `folders.cancel` | edition-draft | extension | either | folders_draft1 \| folders_receive_draft1 | yes | messageId | 8,192 B | sessionId, messageId, transferId, nonce, ciphertext | android, macos, client |
| `folders.cancel.ack` | edition-draft | extension | either | folders_draft1 \| folders_receive_draft1 | no | none | frame | sessionId, transferId | android, macos, client |

`folders.offer`

- `version`: integer, 1
- `folderTransferId`: string, UUID
- `rootName`: string, portable name
- `fileCount`: integer, at most 10,000
- `folderCount`: integer, at most 2,000
- `totalSize`: integer, at most 1 TiB
- `pageCount`: integer, 0 to 128
- `manifestSha256`: string
- `destination`: optional {placeId, path}
- `resume`: boolean
- `skipped`: optional object of counters
- `into`: boolean, optional, default false (files_browse_draft1): entries land directly in the destination, top-level clashes saved as copies, nothing merged, replaced or asked
- `downloadRequestId`: string, UUID, optional (files_browse_draft1): the offer answers that places.download of the receiver
- `resumable`: edition extension (files_resume_draft1): boolean, true only with resume true and to a peer that shows the key; the receiver may name a partial in folders.accept, and the manifest may give files that had not arrived another size and sha256 (same types and paths, in the same order)

Outside the frozen v1 shape (gated by a draft key): `resumable`.

The Mac checks folders_draft1 before sending to a phone, the phone folders_receive_draft1 before sending to a Mac (no destination: a Mac serves no places). Uploads are into with destination; a phone rejects them read_only while it does not allow changes, policy while browsing is off.

`folders.manifest`

- `version`: integer, 1
- `folderTransferId`: string
- `page`: integer
- `entries`: array of at most 256 {type: dir | file, path, size?, sha256?, modified?}

`folders.waiting`

- `version`: integer, 1
- `folderTransferId`: string
- `reason`: destination | conflict
- `timeoutSeconds`: integer

`folders.conflict`

- `version`: integer, 1
- `folderTransferId`: string
- `existing`: string
- `clashingFiles`: integer
- `clashingFolders`: integer
- `newFolderName`: string
- `choices`: array of merge | replace | new_folder | cancel
- `timeoutSeconds`: integer

Answered by `folders.resolve`.

`folders.resolve`

- `version`: integer, 1
- `folderTransferId`: string
- `choice`: merge | replace | new_folder | cancel

`folders.accept`

- `version`: integer, 1
- `folderTransferId`: string
- `rootName`: string
- `destinationLabel`: string
- `choice`: none | merge | replace | new_folder
- `completedBitmap`: string, base64, bit i set when entry i is done
- `freeBytes`: integer or null, free bytes at the chosen destination (files_browse_draft1)
- `partial`: edition extension (files_resume_draft1): object {entry, offset, prefixSha256} or null, only in the answer to an offer with resume and resumable true: the interrupted entry, its verified bytes (a positive multiple of 1,048,576 not above the entry's size, or the size itself) and their base64 SHA-256

Outside the frozen v1 shape (gated by a draft key): `partial`.

`folders.rejected`

- `version`: integer, 1
- `folderTransferId`: string
- `code`: error code
- `entry`: integer, optional
- `neededBytes`: integer, optional
- `freeBytes`: integer, optional

With Files off the receiver sends it outer only, without decrypting the offer.

`folders.entry_failed`

- `version`: integer, 1
- `folderTransferId`: string
- `entry`: integer
- `transferId`: string
- `code`: error code

`folders.complete`

- `version`: integer, 1
- `folderTransferId`: string
- `sentFiles`: integer
- `failedCount`: integer
- `failed`: array of at most 500 {entry, code}

Answered by `folders.result`.

`folders.result`

- `version`: integer, 1
- `folderTransferId`: string
- `status`: complete | incomplete
- `savedFiles`: integer
- `savedBytes`: integer
- `createdFolders`: integer
- `renamedFiles`: integer
- `replacedFiles`: integer
- `failedCount`: integer
- `failed`: array of at most 500 {entry, code}

`folders.cancel`

- `version`: integer, 1
- `folderTransferId`: string
- `reason`: user | timeout | policy | error
- `code`: optional error code

Answered by `folders.cancel.ack`.

#### `settings.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `settings.snapshot` | edition-draft | extension | either | settings_sync_draft1 | yes | messageId | 16,384 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `settings.update` | edition-draft | extension | either | settings_sync_draft1 | yes | messageId | 16,384 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `settings.ack` | edition-draft | extension | either | settings_sync_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `settings.error` | edition-draft | extension | either | settings_sync_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, macos, client |

`settings.snapshot`

- `schema`: integer, 1
- `maxSchema`: integer
- `records`: object of key to {value, changedAt, version, changedBy}, at most 32; every schema 1 key the sender syncs
- `waiting`: optional array of at most 32 keys that are on but wait for a permission on the sender
- `first`: optional bool: the sender has no first-connect answer for the receiver
- `new`: optional bool: the sender has no answer for any device

Answered by `settings.ack`.

Sent by each side when settings_sync_draft1 becomes true on both for the session, including right after connecting. A snapshot never overwrites a chosen value: a setting the receiver never chose (version 0) takes the sender's chosen record; two different chosen values stay and show as Different on <device> with Apply to all. Schema 1 has 24 keys (docs/folders-and-settings-sync.md 8.4); unknown and per-device keys and invalid records are skipped one by one. A payload that fails decryption closes the session; one that fails validation is answered settings.error invalid_message.

`settings.update`

- `schema`: integer, 1
- `records`: object of key to record, at most 32
- `waiting`: optional array of at most 32 keys
- `answered`: optional bool: the asker's person answered the first-connect question

Answered by `settings.ack`.

Local edits and Apply to all (debounced 500 ms), relayed records from other peers, records that won (kept) and were not yet sent to this peer, and waiting list changes (records may be empty). A record that wins by the merge rule is applied.

`settings.ack`

- `schema`: integer
- `ackOf`: string, messageId
- `applied`: array of keys
- `kept`: array of keys

kept lists keys where the receiver's own record won; it sends those records in settings.update unless it already sent them to this peer.

`settings.error`

- `schema`: integer
- `code`: unsupported_schema | invalid_message | rate_limited
- `maxSchema`: integer

rate_limited: more than 20 settings.* messages from this peer in 10 seconds; the extra messages were dropped. Sent at most once per window.

#### `agent.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `agent.hello` | edition-draft | extension | agent-to-phone | agent_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `agent.grants` | edition-draft | extension | phone-to-agent | agent_draft1 | yes | messageId | 8,192 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `agent.grant_request` | edition-draft | extension | agent-to-phone | agent_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `agent.request_result` | edition-draft | extension | phone-to-agent | agent_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `agent.notifications.query` | edition-draft | extension | agent-to-phone | agent_notifications_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `agent.notifications.result` | edition-draft | extension | phone-to-agent | agent_notifications_draft1 | yes | messageId | 24,576 B | sessionId, messageId, nonce, ciphertext | android, cli |

`agent.hello`

- `version`: integer, 1
- `platform`: string, cli
- `app`: string, at most 64 characters
- `os`: string, at most 64 characters

Once per session after features.update; the phone shows app and os on the device page.

`agent.grants`

- `version`: integer, 1
- `grants`: array of {key, state (on | off | waiting), window? (1h | today | 7d | forever), grantedAt?, expiresAt?, scope?}; keys files, clipboard, clipboard_request, notify, ask, ring, battery, codes, notifications

Sent after features.update and on every change, including a window that ended. Read-only on the agent.

`agent.grant_request`

- `version`: integer, 1
- `requestId`: string, UUID
- `keys`: array of 1 to 10 grant names
- `note`: optional string, at most 120 characters

Answered by `agent.request_result`.

The phone posts a notification that opens the device's permissions and marks the grants waiting for 24 hours or until the user decides. 3 an hour.

`agent.request_result`

- `version`: integer, 1
- `ref`: string, the request's messageId
- `requestKind`: string, the request's kind
- `status`: ok | not_granted | rate_limited | invalid | busy | unknown | unsupported
- `retryAfterMs`: optional integer, with rate_limited
- `grant`: optional string, with not_granted

Answers agent.grant_request, and refuses any agent request (notify.post, ask.request, clipboard.update, clipboard.rich, clipboard.request, find.start, ping.request, files.offer, codes.query).

`agent.notifications.query`

- `version`: integer, 1
- `queryId`: string, UUID
- `limit`: optional integer, 1 to 20; default 20

Answered by `agent.notifications.result`, `agent.request_result`.

One bounded active snapshot, never a subscription, reply or dismiss action. Phone grant and authenticated session checked at delivery. No notification content in audit records.

`agent.notifications.result`

- `version`: integer, 1
- `queryId`: string, UUID
- `status`: ok | unavailable
- `notifications`: array of at most the requested limit: {id (128), packageName (256), applicationName (128), title (512), text (2048), postedAt (Unix ms)}; unavailable always empty
- `truncated`: boolean; more eligible items or the size budget was reached

#### `notify.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `notify.post` | edition-draft | extension | agent-to-phone | notify_draft1 | yes | messageId | 4,096 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `notify.result` | edition-draft | extension | phone-to-agent | notify_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, cli |

`notify.post`

- `version`: integer, 1
- `notifyId`: string, UUID
- `title`: string, 1 to 120 characters
- `body`: optional string, at most 1,000 characters
- `priority`: normal | high
- `tag`: optional string, at most 64: replaces this device's earlier notification with that tag
- `from`: optional string, at most 64, shown as says it is from

Answered by `notify.result`, `agent.request_result`.

Posted as plain text in the Agent messages channel. 30 an hour, burst 5; high priority 10 an hour.

`notify.result`

- `version`: integer, 1
- `notifyId`: string, UUID
- `status`: posted

#### `ask.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `ask.request` | edition-draft | extension | agent-to-phone | ask_draft1 | yes | messageId | 4,096 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `ask.posted` | edition-draft | extension | phone-to-agent | ask_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `ask.answer` | edition-draft | extension | phone-to-agent | ask_draft1 | yes | messageId | 4,096 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `ask.dismissed` | edition-draft | extension | phone-to-agent | ask_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `ask.expired` | edition-draft | extension | phone-to-agent | ask_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `ask.cancel` | edition-draft | extension | agent-to-phone | ask_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `ask.cancelled` | edition-draft | extension | phone-to-agent | ask_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, cli |
| `ask.status` | edition-draft | extension | agent-to-phone | ask_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, cli |

`ask.request`

- `version`: integer, 1
- `askId`: string, UUID (UUIDv7 from the agent; a retry never posts twice)
- `title`: string, 1 to 120 characters
- `body`: optional string, at most 1,000 characters
- `options`: array of 0 to 3 {id ([a-z0-9_-]{1,32}), label (1 to 20 characters)}; at most 2 with allowText; at least one option or allowText
- `allowText`: boolean
- `textHint`: optional string, at most 40 characters
- `requireUnlock`: boolean
- `expiresAt`: integer, Unix ms, at most 24 hours ahead
- `from`: optional string, at most 64 characters

Answered by `ask.posted`, `agent.request_result`.

A high-importance notification in Agent questions. 20 an hour, 3 pending per agent, 10 on the phone.

`ask.posted`

- `version`: integer, 1
- `askId`: string, UUID

`ask.answer`

- `version`: integer, 1
- `askId`: string, UUID
- `option`: optional string, an option id
- `text`: optional string, at most 1,000 characters
- `answeredAt`: integer, Unix ms

Kept for 24 hours and sent again at the start of each session until the ask ends.

`ask.dismissed`

- `version`: integer, 1
- `askId`: string, UUID

`ask.expired`

- `version`: integer, 1
- `askId`: string, UUID

`ask.cancel`

- `version`: integer, 1
- `askId`: string, UUID

Answered by `ask.cancelled`.

`ask.cancelled`

- `version`: integer, 1
- `askId`: string, UUID

`ask.status`

- `version`: integer, 1
- `askId`: string, UUID

Answered by `ask.posted`, `ask.answer`, `ask.dismissed`, `ask.expired`, `ask.cancelled`, `agent.request_result`.

#### `agents.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `agents.state` | edition-draft | extension | phone-to-mac | agents_mirror_draft1 | yes | messageId | 45,056 B | sessionId, messageId, nonce, ciphertext | android, macos |
| `agents.grant_set` | edition-draft | extension | mac-to-phone | agents_mirror_draft1 | yes | messageId | 512 B | sessionId, messageId, nonce, ciphertext | android, macos |

`agents.state`

- `version`: integer, 1
- `agents`: array of {deviceId, name, platform, app, os, pairedAt, lastSeenAt?, online, route?, grants (as in agent.grants), activity (newest 50 audit entries {at, action, outcome, detail?})}

After features.update with the key on both sides and on every change, at most once a second.

`agents.grant_set`

- `version`: integer, 1
- `requestId`: string, UUID
- `deviceId`: string, the agent
- `key`: string, a grant name
- `on`: boolean
- `window`: 1h | today | 7d | forever, with on

Answered by `agents.state`.

Applied as if switched on the phone, recorded as changed on that Mac.

#### `dialer.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `dialer.status` | edition-draft | draft | phone-to-mac | dialer_draft1 | yes | messageId | 2,048 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `dialer.contacts` | edition-draft | draft | mac-to-phone | dialer_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `dialer.contacts_result` | edition-draft | draft | phone-to-mac | dialer_draft1 | yes | messageId | 16,384 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `dialer.recents` | edition-draft | draft | mac-to-phone | dialer_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `dialer.recents_result` | edition-draft | draft | phone-to-mac | dialer_draft1 | yes | messageId | 40,960 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `dialer.call` | edition-draft | draft | mac-to-phone | dialer_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `dialer.call_result` | edition-draft | draft | phone-to-mac | dialer_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |

`dialer.status`

- `version`: integer, 1
- `place`: boolean: CALL_PHONE allowed, so a call can start without a tap on the phone
- `confirm`: boolean: the phone's Ask on this phone first switch is on, so every call waits for a tap there
- `contacts`: on | off | unavailable: READ_CONTACTS allowed, not allowed, or not in this build (an unknown value reads as off)
- `recents`: on | off | unavailable: READ_CALL_LOG, as contacts
- `whatsapp`: boolean: WhatsApp or WhatsApp Business is on the phone and contacts is on
- `sims`: array of at most 4 {subId (integer), slot (0 to 3), label (at most 64)}, as in sms.status; empty when the phone cannot list them; an invalid entry is dropped

Sent after each features.update that shows the key on both sides, and when a permission, a switch or the SIM list changes.

`dialer.contacts`

- `version`: integer, 1
- `requestId`: string, UUID
- `query`: string, 1 to 64 UTF-16 units, not only spaces: a name, or part of a number

Answered by `dialer.contacts_result`.

At most 30 in 10 seconds per Mac; more are answered with error rate_limited.

`dialer.contacts_result`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `contacts`: array of at most 20 {id (integer, at least 1), name (1 to 128), starred (optional boolean), numbers (at most 8 {address (1 to 64), label (optional, at most 32)}), whatsapp (optional, at most 4 {address (at most 64), voice (optional integer, the data row, at least 1), video (optional, as voice)}, each with voice or video)}; a contact with neither a number nor a WhatsApp entry, or with an invalid field, is dropped
- `error`: optional: disabled | permission | unavailable | rate_limited (contacts is then empty)

The phone stops adding contacts before the plaintext limit. Nothing is kept on the Mac beyond the open window.

`dialer.recents`

- `version`: integer, 1
- `requestId`: string, UUID
- `limit`: integer, 1 to 50

Answered by `dialer.recents_result`.

At most 10 in 10 seconds per Mac; more are answered with error rate_limited.

`dialer.recents_result`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `calls`: array, newest first, of at most 50 {id (integer, at least 1), address (at most 64; empty for a private or unknown number), name (optional, at most 128), type: incoming | outgoing | missed | rejected | blocked | voicemail (an unknown type reads as incoming), date (Unix ms), duration (seconds, at least 0), subId (optional integer)}; an invalid entry is dropped
- `error`: optional: disabled | permission | unavailable | rate_limited (calls is then empty)

`dialer.call`

- `version`: integer, 1
- `requestId`: string, UUID
- `via`: phone | whatsapp_voice | whatsapp_video
- `address`: with phone only: 3 to 15 digits with an optional leading +; spaces, parentheses, dots and hyphens are removed (as calls.request)
- `subId`: integer, optional, with phone only: the SIM to call from (absent: the phone's default, which may ask on the phone)
- `dataId`: integer, at least 1, with whatsapp_voice or whatsapp_video only: the WhatsApp row from dialer.contacts_result

Answered by `dialer.call_result`.

A remote action: refused unless this Mac is allowed on the phone. At most one every 3 seconds and 10 in 10 minutes per Mac. Emergency numbers are refused. The phone checks that dataId is a WhatsApp row of that kind before opening it. Every call started from a Mac is an entry in the phone's activity stream; numbers and names are never logged.

`dialer.call_result`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `result`: started | confirm | refused (an unknown result reads as refused). started: the phone's call screen or WhatsApp is open; confirm: a notification on the phone starts it when tapped
- `reason`: with refused only: disabled | permission | invalid | emergency | no_sim | rate_limited | not_found | unavailable | failed (an unknown or missing reason reads as failed)

#### `presence.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `presence.state` | edition-draft | draft | mac-to-phone | device_presence_draft1 | yes | messageId | 512 B | sessionId, messageId, nonce, ciphertext | android, macos, client |

`presence.state`

- `version`: integer, 1
- `sequence`: integer 1..9007199254740991, increasing within the authenticated session
- `state`: active | idle | locked | unknown
- `idleSeconds`: integer 0..86400, only for active (0..119) or idle (120..86400)

Trusted protocol-2 peers only, both presence keys enabled. Receiver freshness uses its monotonic arrival clock and expires at 20 seconds. New session, disconnect, revocation and forgetting invalidate activity. No keys, app names or screen content. Aggregate idle sampled every two seconds only with subscribers; state/input changes or ten-second keepalive publish. Lock/sleep reports immediately. Sequence fences survive same-session opt-out. Shared vectors: protocol/test-vectors/device-presence-v1.json.

#### `machine.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `machine.request` | edition-draft | draft | either | machine_files_draft1 | yes | messageId | 45,056 B | sessionId, messageId, nonce, ciphertext | cli |
| `machine.response` | edition-draft | draft | either | machine_files_draft1 | yes | messageId | 45,056 B | sessionId, messageId, nonce, ciphertext | cli |

`machine.request`

- `version`: integer, 1
- `id`: string, UUID chosen by the asker
- `op`: list | put | entries | same | finish | get | cancel; each with its own fields (docs/protocol.md, Files between machines)
- `batch`: string, UUID, with every op but list
- `caller`: optional string, at most 64 characters, with list, put and get: the calling program for the other machine's log; a claim, never a permission

Answered by `machine.response`.

Between two installs of the bridgey command only. For every request the receiver checks, in this order: machines are enabled here, the peer is a trusted machine here, the access the op needs, and the folder policy. Nothing the peer sends can stand in for any of them. The files of a batch travel as files.offer with one more encrypted field, machine {batch, i}, and are placed by the batch.

`machine.response`

- `version`: integer, 1
- `id`: string, the request's
- `ok`: boolean
- `last`: boolean, false while more parts of the answer follow; an empty part says the other end is still working
- `error`: with ok false: {code ([a-z_]{1,32}), message (at most 1,000 characters)}

The other fields depend on the op (docs/protocol.md, Files between machines). An answer whose id nobody waits for is ignored.

#### `contacts.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `contacts.status` | edition-draft | draft | phone-to-mac | contacts_sync_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `contacts.changed` | edition-draft | draft | phone-to-mac | contacts_sync_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `contacts.sync` | edition-draft | draft | mac-to-phone | contacts_sync_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `contacts.page` | edition-draft | draft | phone-to-mac | contacts_sync_draft1 | yes | messageId | 40,960 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `contacts.photos` | edition-draft | draft | mac-to-phone | contacts_sync_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `contacts.photos_result` | edition-draft | draft | phone-to-mac | contacts_sync_draft1 | yes | messageId | 40,960 B | sessionId, messageId, nonce, ciphertext | android, macos, client |

`contacts.status`

- `version`: integer, 1
- `access`: on | off | unavailable: READ_CONTACTS allowed, not allowed, or not in this build (an unknown value reads as off)

Sent after each features.update that shows the key on both sides, and when the permission changes. With on the computer syncs; with anything else it deletes its copy.

`contacts.changed`

- `version`: integer, 1

Something changed on the phone: the computer syncs from its cursor. At most one every 5 seconds.

`contacts.sync`

- `version`: integer, 1
- `requestId`: string, UUID
- `since`: optional string, 1 to 128 printable ASCII characters: the cursor of the last page, exactly as the phone sent it (absent: from the start)
- `limit`: integer, 1 to 200

Answered by `contacts.page`.

At most 60 in 10 seconds per computer, counted with contacts.photos for contacts; more are answered with error rate_limited, and the computer waits 10 seconds.

`contacts.page`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `contacts`: array of at most 200 {id (integer, at least 1), name (1 to 128), starred (optional boolean), numbers (1 to 8 {address (1 to 64), label (optional, at most 32)}), photo (optional string, 1 to 32: changes when the photo does)}, new or changed since the cursor; an invalid contact is dropped
- `removed`: array of at most 2,000 integers: contacts that are gone or have no number left (missing reads as none; an invalid one is dropped)
- `cursor`: string, 1 to 128 printable ASCII characters, required without error: where the next sync starts. Opaque to the computer
- `more`: boolean: ask again from cursor now
- `reset`: boolean: the cursor is not this phone's any more, so the computer deletes its copy and starts without one; the page is then empty
- `error`: optional: disabled | permission | unavailable | rate_limited (an unknown one reads as unavailable; the page is then empty and has no cursor)

Changes in the order they happened, so a page never skips one and an interrupted copy goes on where it stopped. A computer keeps at most 10,000 contacts.

`contacts.photos`

- `version`: integer, 1
- `requestId`: string, UUID
- `ids`: array of 1 to 8 different integers, at least 1: contacts whose photo the computer does not have yet

Answered by `contacts.photos_result`.

One request at a time. A computer keeps at most 1,000 photos, starred contacts first.

`contacts.photos_result`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `photos`: array of at most 8 {id, photo (the contact's photo value), data (base64 JPEG, at most 3,072 bytes and 96 by 96 pixels)}; a contact without a photo is left out, an invalid entry is dropped
- `error`: optional, as contacts.page (photos is then empty)

#### `calllog.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `calllog.status` | edition-draft | draft | phone-to-mac | call_history_sync_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `calllog.changed` | edition-draft | draft | phone-to-mac | call_history_sync_draft1 | yes | messageId | 256 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `calllog.sync` | edition-draft | draft | mac-to-phone | call_history_sync_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `calllog.page` | edition-draft | draft | phone-to-mac | call_history_sync_draft1 | yes | messageId | 40,960 B | sessionId, messageId, nonce, ciphertext | android, macos, client |

`calllog.status`

- `version`: integer, 1
- `access`: on | off | unavailable: READ_CALL_LOG allowed, not allowed, or not in this build (an unknown value reads as off)

Sent after each features.update that shows the key on both sides, and when the permission changes. With on the computer syncs; with anything else it deletes its copy.

`calllog.changed`

- `version`: integer, 1

Something changed on the phone: the computer syncs from its cursor. At most one every 5 seconds.

`calllog.sync`

- `version`: integer, 1
- `requestId`: string, UUID
- `since`: optional string, 1 to 128 printable ASCII characters: the cursor of the last page, exactly as the phone sent it (absent: from the start)
- `limit`: integer, 1 to 200

Answered by `calllog.page`.

At most 60 in 10 seconds per computer, counted with contacts.photos for contacts; more are answered with error rate_limited, and the computer waits 10 seconds.

`calllog.page`

- `version`: integer, 1
- `requestId`: string, echoes the request
- `calls`: array of at most 200 {id (integer, at least 1), address (at most 64; empty for a private or unknown number), name (optional, at most 128), type: incoming | outgoing | missed | rejected | blocked | voicemail (an unknown type reads as incoming), date (Unix ms), duration (seconds, at least 0), sim (optional, at most 64: the SIM's label, on a phone with two)}, new or changed since the cursor; an invalid call is dropped
- `present`: with more false only: array of at most 1,000 [first, last] ranges of call ids, ascending and apart, that the phone still has among its newest 1,000 calls. The computer deletes every call outside them; missing deletes nothing, and a malformed list makes the page malformed
- `cursor`: string, 1 to 128 printable ASCII characters, required without error: where the next sync starts. Opaque to the computer
- `more`: boolean: ask again from cursor now
- `reset`: boolean: the cursor is not this phone's any more, so the computer deletes its copy and starts without one; the page is then empty
- `error`: optional: disabled | permission | unavailable | rate_limited (an unknown one reads as unavailable; the page is then empty and has no cursor)

Android keeps no list of deleted calls, so present says what is left. A computer keeps the newest 1,000 calls.

#### `guest.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `guest.state` | edition-draft | draft | either | guest_draft1 | yes | messageId | 1,024 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `guest.text` | edition-draft | draft | either | guest_draft1 | yes | messageId | 40,960 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `guest.text.ack` | edition-draft | draft | either | guest_draft1 | no | echoes messageId | frame | sessionId, messageId | android, macos, client |
| `guest.wait` | edition-draft | draft | either | guest_draft1 | no | none | frame | sessionId, transferId | android, macos, client |

`guest.state`

- `version`: integer, 1
- `secondsLeft`: integer 0..86400: how long the sender keeps the receiver as a guest, rounded up; 0 only when the sender ended it

From the side that chose guest: first on every session, before its features.update, so also to peers that ignore the kind; again after Extend; 0 when it ends. The receiver treats the sender as a guest link too, ends when it does and deletes the sender's record. It only ever takes access away. A payload out of range is ignored.

`guest.text`

- `version`: integer, 1
- `text`: string, 1 to 32,768 bytes of UTF-8

Answered by `guest.text.ack`.

Only on a guest link, in either direction. Shown to read, and copied only by the person: never put on the clipboard by the app. At most 20 links and texts a minute from one device; more are dropped. Text is never logged.

`guest.text.ack`

The text with this messageId is shown.

`guest.wait`

Only on a guest link, for a files.offer: the receiver is asking its person, who has 120 seconds. The sender lengthens its wait for the answer once, to at least 120 and at most 130 seconds past this message. files.accept or files.cancel follows.

#### `account.*`

| Kind | Status | v1 (proposed) | Direction | Feature | Encrypted | Replay | Max plaintext | Envelope | Implemented |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `account.invite` | edition-draft | draft | either | account_draft1 | yes | messageId | 45,056 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `account.join` | edition-draft | draft | either | account_draft1 | yes | messageId | 45,056 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `account.joined` | edition-draft | draft | either | account_draft1 | yes | messageId | 45,056 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `account.list` | edition-draft | draft | either | account_draft1 | yes | messageId | 45,056 B | sessionId, messageId, nonce, ciphertext | android, macos, client |
| `account.key` | edition-draft | draft | either | account_draft1 | yes | messageId | 45,056 B | sessionId, messageId, nonce, ciphertext | android, macos, client |

`account.invite`

- `version`: integer, 1
- `via`: account | tailscale
- `again`: optional boolean: the sender has started a new list and asks a device of the old one. Taken by a listed device only from one on the same list
- `list`: with again: base64url ID of the new list. After a no the receiver ignores the same one for good and any other by this device for a day

A listed device asks a device it is already paired with to join its list. The one kind here that is sent to, and taken by, a device that does not show the key: older versions ignore it. The device shows a question and answers with account.join after a yes; nothing is signed before that.

`account.join`

- `version`: integer, 1
- `via`: account | tailscale
- `platform`: android | ios | macos | windows | linux; anything else is refused
- `seal`: base64url, 32 bytes: X25519 public key
- `write`: base64url, 32 bytes: Ed25519 public key

Answered by `account.joined`, `account.list`.

From a new device to the one whose six digits a person just compared, or after a yes to account.invite. The device ID and identity key are the session's, never the message's.

`account.joined`

- `version`: integer, 1
- `scope`: all | device | none: none is Not me, and also the answer of a paired device that declines account.invite
- `waiting`: optional boolean: with all, a listed computer still has to check the device over Tailscale
- `helpers`: with waiting: array of at most 20 {deviceId, key}, the computers that can; no names

Read only from the device the receiver joins through, or one it named as a helper.

`account.list`

- `version`: integer, 1
- `list`: base64url, 32 bytes: the list's ID
- `state`: base64url digest of every entry: two lists are the same exactly when these are
- `me`: base64url, the sender's own membership: a stolen device can name another one under the same device ID and key
- `lock`: optional {by, key, sig}: which box key is in force, signed by a listed device for the devices that are off now, or null
- `key`: base64url ID of the box key the sender holds, or null
- `data`: base64url digest of the settings and own data the sender holds
- `entries`: optional base64url: the list ID, the roots and every entry, or a piece of them
- `part`: with a piece: [n, of], n from 0. Pieces come in order and count only once all are there
- `answer`: optional boolean: do not answer with entries again
- `settings`: optional object, setting key to signed record
- `own`: optional object, member to that device's signed data
- `all`: optional boolean: with settings and own, the last message that brings all of them. A device that has just joined shares no settings of its own before it

Answered by `account.list`, `account.key`.

Only between listed devices, and to a device that joins. The receiver checks every entry and record itself and drops what does not count. Sent without entries when two listed devices connect, before other features start. A device that is off the list gets one with its own removal and who signed that, and nothing it sends is read.

`account.key`

- `version`: integer, 1
- `key`: base64url, 32 bytes: the box key

Only to a listed device. The receiver keeps it only when the lock in force names this key.

<!-- END GENERATED -->
