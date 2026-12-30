# Bridgey Protocol v1

Status: mixed implementation reference and future design draft. The native
clients currently use newline-delimited JSON over TCP, **not TLS/WebSockets**.
The proposed WebSocket envelope and `core.hello` negotiation below are future
design, not the wire format shipped in 0.5/0.6. JSON is UTF-8 encoded.

## Current native transport (0.5/0.6)

`PairingMessage` / Android `Message` use `kind`, `sessionId`, optional
`messageId`, and message-specific fields. Encrypted payloads use base64 `nonce`
and `ciphertext` (AES-GCM ciphertext followed by its authentication tag).
Native frames have a 65,536-byte limit. The session ID salts HKDF-SHA-256 for
ephemeral P-256 ECDH; the shared info is `bridgey-pairing-v1`. The displayed code
is derived from the first four key bytes modulo 1,000,000. Confirmation HMACs
bind identity keys; P-256 signatures bind session ID, ordered device IDs and
ephemeral keys. Trusted reconnects verify the stored peer signing identity.

Reconnects (Round Robin edition): both peers redial a dropped trusted peer at
its last known addresses, whichever side dialled before. A reconnect's
`pairing.offer` carries an optional `targetDeviceId`, the trusted peer it is
meant for; a receiver with another device ID closes the socket without a
pairing prompt, and a dialler whose `pairing.answer` names another device
closes too. Older clients ignore the field. When both sides dial at once, both
keep the socket dialled by the lower device ID (newer one if the same side
dialled both), unless the live one has gone silent for one and a half
heartbeat intervals (15 s; 40 s on a tunnel): then the new socket wins,
whichever side dialled it, because the other end has evidently dropped the old
one. Values and trade-offs: `docs/reconnect-reliability.md`.

Payload encryption is application-layer protection, not TLS. Routing headers
and some acknowledgements remain outside the encrypted payload; traffic
metadata is visible. Replay caches are bounded and session-local, not persistent.
The future transport design must not be advertised as an implemented guarantee.

## Discovery

Browse and publish DNS-SD service type `_bridgey._tcp.local.`. TXT values are
UTF-8 and advisory:

| Key | Meaning | Limit |
| --- | --- | --- |
| `id` | Stable random UUID, used only as a hint before authentication | 36 bytes |
| `name` | User-visible device name | 64 bytes |
| `version` | Highest supported envelope major version | 8 bytes |
| `platform` | `android`, `macos`, or a future identifier | 16 bytes |

The SRV port identifies the TLS WebSocket listener. TXT, hostnames, addresses,
and ports are attacker-controlled until the peer authenticates. Implementations
must deduplicate discoveries by service instance and refresh endpoints on every
network change.

### Pairing over the tailnet (Round Robin edition, phase 2)

Devices on the same Tailscale tailnet can pair without sharing a local network
([mesh-and-codes.md](mesh-and-codes.md#phase-2-2026-11-04)). Nothing new on the wire: the dialling side opens plain TCP
to the other's tailnet address, port 42458, and makes the normal protocol 2 first pairing of this section (committed
offer, reveal, the six-digit code compared on both ends, `bridgey-auth-v1` transcript, envelope tags). The receiving
side answers only while it allows pairing (Allow pairing or the pairing screen on the apps, `bridgey pair --allow`
on a server, which accepts connections only from Tailscale's ranges 100.64.0.0/10 and fd7a:115c:a1e0::/48, three a
minute, one pairing). Discovery is advisory: the Mac and `bridgey tailnet` read `tailscale status --json` and knock on
port 42458 at each online peer; a name or address can also be typed. A tailnet entry has no device ID until the pairing
authenticates. After pairing, the two set a pair secret (`connect.setup`) and reconnect over Connect anywhere tunnels.
Any first pairing made over a tailnet address starts restricted on the phone and the Mac until the person taps Trust as
my device, whatever the other device says it is. A server (`agent_draft1`, `notify_draft1` and `ask_draft1` in its own
authenticated map) stays restricted:
on the phone it is an agent with every grant off, on a Mac every feature reads off for it and anything it sends beyond
the session and `connect.*` is dropped. The kind is never taken from discovery.

## Framing and envelope

After the TLS WebSocket opens, each text frame contains exactly one JSON object:

```json
{
  "version": 1,
  "id": "018f5228-76c7-7b37-a42c-3cfe6f78219a",
  "type": "clipboard.update",
  "timestamp": 1786550000000,
  "replyTo": null,
  "expectsReply": false,
  "payload": {}
}
```

`id` is unique per sender (UUIDv7 recommended). `timestamp` is Unix epoch
milliseconds and is used for diagnostics/expiry, not message ordering. `replyTo`
correlates a response or acknowledgement. Receivers keep a bounded, persistent
window of recently accepted IDs per peer; a repeated ID is acknowledged if
needed but its side effect is not executed again.

Limits before negotiation for the planned capability envelope are 256 KiB per
JSON frame, depth 32, string length 128 KiB, and 1,024 keys. The current native
newline transport intentionally applies a stricter 65,536-byte frame limit
before UTF-8/JSON decoding. A malformed, oversized, or unterminated frame closes
the session before plugin dispatch. File chunks remain bounded independently.

## Session negotiation

The first authenticated application message is `core.hello`:

```json
{
  "deviceId": "550e8400-e29b-41d4-a716-446655440000",
  "deviceName": "Semyon's MacBook Pro",
  "platform": "macos",
  "protocolVersions": [1],
  "capabilities": ["battery.send.v1", "clipboard.v1", "files.v1", "notifications.receive.v1"]
}
```

The selected version is the highest intersection. Capability negotiation is the
set intersection; absence means disabled. Device ID must match the identity
bound to the pinned key. No common version closes the connection with
`unsupported_version`.

Core types are `core.hello`, `core.ack`, `core.error`, `core.ping`, and
`core.pong`. An acknowledgement payload contains `status` (`accepted`,
`completed`, or `rejected`). Errors contain a stable `code`, safe `message`, and
optional details. Error text must not disclose secrets.

The current native clients also exchange an authenticated, encrypted
`features.update` message after pairing and whenever local policy changes. Its
version 1 payload contains a complete boolean map for `clipboard`, `files`,
`notifications`, `battery`, `find_device`, `ping`, `calls`, `links`, and `media`. A UI action is
available only when both peers report the corresponding feature as enabled. Clients
predating this message are treated as enabling the original v1 features for
compatibility; the later `calls`, `ping`, `links`, and `media` features are disabled unless a peer
advertises them explicitly. Draft keys (`clipboard_files_draft1`, `remote_input_draft1`,
`sms_codes_draft1`, `email_codes_draft1`, `mac_actions_draft1`, `links_open_draft1`, `focus_sync_draft1`, `camera_draft1`, `updates_draft1`,
`screen_draft1`, `screen_control_draft1`, `connect_draft1`, `files_fast_draft1`, `files_resume_draft1`, `lan_first_draft1`, `lan_first_draft2`, `dialer_draft1`, `contacts_sync_draft1`, `call_history_sync_draft1`, and for agent devices `agent_draft1`, `notify_draft1`,
`ask_draft1`, `clipboard_request_draft1`, `agent_codes_draft1`, `agents_mirror_draft1` and `codes_detect_draft1`, and from phones
`notification_app_off_draft1`) are optional booleans described in their own sections; a missing draft key means `false`. Macs also send
`handoff_takeover_draft1` (always `true`): settings sync sends the Mac-only `handoff.takeover` setting only to peers that
show it. They send `remote_edit_draft1` while remote control is on and granted to that device. Phones, Macs and computers
send `media_peers_draft1` while Media is on for that device ([Media of every device](#media-of-every-device-media_peers_draft1)).

**How many keys.** A map carries at most 128 keys, each 1 to 64 bytes (`protocol/messages.json` lists 56, and a sender
sends only listed keys). A receiver reads every key it knows from any map that fits in a frame, however many other keys
it holds, and never closes the session because a map is larger: Android and the Mac look up each key they know, and
`rust/client` reads every listed key first and keeps unknown ones, for its host app, only until it holds 128. Keys over
64 bytes may be ignored. The vectors "a map of 128 keys is read in full" and "over 128 keys, every known key is still
read" in `protocol-v1.json` pin this on Android, the Mac and `rust/client`; the `bridgey` command keeps the whole map.

## Pairing flow

Pairing runs only after a user selects a discovered peer. What the native clients
do (protocol 2, v0.10):

1. The initiator creates an ephemeral P-256 key pair and sends `pairing.offer`
   with `protocolVersion: 2`. For a first pairing (the target is not already
   trusted) the offer carries `commitment`, the base64 SHA-256 of
   `"bridgey-commit-v2", sessionId, publicKey` (each field length-prefixed), and
   no `publicKey`. A reconnect to a trusted device sends `publicKey` instead,
   because that device's pinned identity signature authenticates it.
2. The responder answers with its own ephemeral key and `protocolVersion: 2`
   before it has seen the initiator's key.
3. After a commitment, the initiator sends `pairing.reveal` with its `publicKey`.
   The responder checks it against the commitment and fails the pairing on a
   mismatch.
4. Both derive the session key with ECDH and HKDF-SHA-256 (salt SHA-256 of the
   session ID, info `bridgey-pairing-v1`). The six-digit code of a protocol 2
   first pairing comes from its own label, `bridgey-sas-v2` over the initiator's
   and the responder's ephemeral keys, not from session key bytes. It is never
   sent over the network.
5. Each user explicitly confirms; peers exchange `pairing.confirm` with an HMAC
   proof and an identity signature over the session ID, device IDs and both
   ephemeral keys. Trust is stored only after both confirmations verify.

Because neither side can choose its ephemeral key after seeing the other's, an
active attacker in the middle cannot search for keys that make the two codes
match; each attempt is a one in a million guess that the user sees as a new
prompt. Pairing frames are only taken in order (the dialled end takes the offer
and the reveal, the dialler the answer), so an answer cannot stand in for the
reveal. Offers from other devices are limited to three a minute.

When both ends sent `protocolVersion: 2`, every frame after pairing carries
`tag`: base64 HMAC-SHA-256, under HMAC(session key, `bridgey-envelope-v2`), of the
sender's device ID and every envelope field (length-prefixed, an absent or empty
field written as length 0xFFFFFFFF). A frame with a missing or wrong tag is dropped, as
is any non-pairing frame on a session that has not authenticated; 16 dropped
frames close the connection. A device that once authenticated with protocol 2 is
pinned to it, so a later session without tags is refused. Shared vectors are in
`protocol/test-vectors/crypto-v1.properties` (from
`protocol/tools/crypto_v2_vectors.py`).

Compatibility: a protocol 1 client (0.9 and earlier, and upstream Bridgey)
still reconnects to a trusted protocol 2 client until the pair has once
connected on protocol 2. A first pairing needs protocol 2 on both ends, in both
directions: a protocol 2 client neither sends nor accepts an offer without a
commitment from a device it does not trust, because a man in the middle could
grind the protocol 1 leg to the code it saw on the other. Update both apps to
pair. Each answered offer from an untrusted device counts toward the three a
minute, whether or not it reveals.

Committed offers are answered only while this end allows pairing (Allow
pairing for two minutes, or a pairing screen open); otherwise the answer is
`pairing.cancel` with `not_armed`, and the dialler waits for Allow pairing and
dials again every 3 s for two minutes.

Crossed pairing (Round Robin edition, 0.10.0-rr.1-beta.19). When both people
start pairing with each other at once, each end dials the other and holds an
offer from the device it is itself pairing with. That mutual intent counts as
Allow pairing for that one device only, and exactly one of the two dials goes
on: the one from the lower device ID (compared as lowercase text).

- The end with the higher device ID answers the lower one's committed offer
  even when pairing is not allowed there. Its own dial or its wait for Allow
  pairing is parked, not dropped: if the answered offer ends before its code
  shows, the parked pairing resumes (dialling again, inside the same two
  minutes of waiting for Allow pairing). Once the code shows, the answered
  pairing is the user's pairing.
- The end with the lower device ID refuses the higher one's committed offer with
  `not_armed`, as before, but shows no "wants to pair" card: its own dial is
  answered by the other end instead. If its own dial then meets `not_armed` from
  that device too (that device found this end by address and does not know its
  ID), the rule stops applying to that device for this pairing: its next offer
  gets the usual card, and Allow pairing answers it.
- "The device it is pairing with" is the device the user tapped: its discovered
  ID (Bonjour TXT `id`) is passed in with the tap, never looked up by address.
  The offer must claim that ID and come from an address this end dialled or
  discovery listed for that device (IPv4-mapped forms are the same address;
  link-local and tunnelled offers never match). The rule applies only while the
  user's own pairing commits (a first pairing, or one with a code again) and is
  before the answer or waiting for Allow pairing; a reconnect to a trusted
  device never uses it. An offer from any other ID or address, an uncommitted
  (reconnect) offer, or an offer carrying this end's own ID gets the usual
  rules. Without a discovered ID the rule never applies, and the two ends behave
  as before.
- Nothing else changes: the answered offer still counts toward the three a
  minute, the initiator (the lower ID) still commits and reveals, and both people
  still compare and confirm the six-digit code.
- What a spoofer can still do: a device on the same network that copies the
  tapped device's ID and also sends from that device's address (address
  spoofing on the LAN) can get its offer answered as a crossed pairing. That
  sets the user's own pairing aside and shows a code from the spoofer; it does
  not pair, because the user compares the code with the device they tapped,
  and the spoofer cannot steer the code. Hanging up before the code brings the
  user's own pairing back. A spoofer that only copies the ID gets the usual
  rules and changes nothing: `not_armed`, or, while pairing is allowed here
  (Allow pairing, or a pairing screen open), an answer and then `busy` before its
  code shows, with the user's own pairing still going on. Allow pairing does not
  widen the address check.
- One case stays as before: an end that dialled by address only (no discovered
  ID) and then taps Allow pairing still refuses the other device's offer as
  busy while its own dial runs; cancelling its own pairing first works.

Pairing offers expire after two minutes and cannot be silently retried. The
short code is a human MITM check, not a password. Detailed primitive and storage
requirements are in `SECURITY.md`.

## Plugin messages

### Quick actions (native 0.6)

`quick.request`, `quick.result` and `media.state` are AES-GCM-encrypted payloads
accepted only in the current connected session. Requests/results are limited
to 8 KiB plaintext; media state to 32 KiB. The normal 65,536-byte frame bound
still applies. Unknown versions, malformed values and stale sessions are ignored.

Requests contain `version: 1`, UUID `requestId`, `feature`, `action`, string
`value`, and positive integer `sequence` (at most 2^53−1). Receivers retain a
per-feature sequence high-water mark for the entire session, independent of
the outer message ID/replay cache; old encrypted requests cannot re-execute by
changing that ID. Sender sequences increase and requests are not auto-retried.
An authenticated result echoes the inner requestId and feature with boolean
`accepted`. Pending operations time out after eight seconds and are cleared
on disconnect or feature disable. Timeout means “not confirmed”, not an assertion
that an operation definitely never reached the other peer.

- `links` / `offer`: 4,096 UTF-8 bytes maximum, HTTP(S) only, nonempty host,
  no user credentials, whitespace/control characters or backslashes, valid
  optional port. One pending received link per device; a second is declined.
  Acceptance means queued for explicit local Open/Dismiss, **not** opened.
- `media`: Android → Mac (and [any device](#media-of-every-device-media_peers_draft1)), only `toggle`, `pause`, `next`, `previous`, `seek`
  (integer seconds 0…604800), `volume` (integer 0…100). The Mac must locally
  opt in and choose a player: Automatic (whatever is playing), Music, Spotify
  or another app. Music and Spotify commands map to fixed player AppleScript
  instructions; Automatic and other apps map to fixed MediaRemote command
  numbers sent to the system's Now Playing app (a chosen app only while it is
  the app playing). Never received source code or a remote shell. Automation
  failures, a busy player and a command the player does not offer are reported
  as rejected. Accepted means the player command completed, not that a
  particular track must exist.
- `media.state`: Mac → Android; `version`, `player` (the app's name, at most
  64 characters: `Music`, `Spotify`, the app playing in Automatic, or `Off`),
  `title`/`artist` (256 characters each), boolean `playing`, integer
  `position`/`duration` (0…604800), `volume` (0…100), bounded `detail`.
  Optional `controls` lists the commands the player takes (`toggle`, `pause`,
  `next`, `previous`, `seek`, `volume`); Now Playing players have no volume.
  Without `controls` (a Mac from before it), the phone offers every control.
  The phone enables controls for any named player while `detail` is empty.
  Optional base64 `artwork` contains at most 16 KiB JPEG, at most 128×128
  pixels. The receiver validates both encoded size and decoded dimensions
  before allocating a bitmap.

Music artwork comes from player automation, and Now Playing artwork from
MediaRemote, not filesystem browsing; it is optional and may be unavailable.
Spotify artwork is not downloaded. Metadata
refreshes after commands/settings changes and on the ten-second heartbeat.

#### Media of every device (`media_peers_draft1`)

Draft, edition only. `media` alone keeps its v1 meaning: a phone shows and controls a computer's player. With this
key any of the person's own devices can be the one that plays, and a Mac can show and control it. It adds no kinds and
no fields: `media.state`, `quick.request` with `feature: "media"` and `quick.result` keep their payloads, limits,
validation, `messageId` window and per-feature sequence in the new directions.

**When it counts.** A device sets the key while its own Media switch is on for that peer. The new directions work
only while both ends show both `media` and `media_peers_draft1`, on a protocol 2 session. A server never sets it, and
a restricted device (paired over the tailnet and not trusted yet) is treated as one: it is sent no state and no
command, and what it sends is ignored. A peer without the key never receives any of this.

| Direction | What is new |
| --- | --- |
| phone to Mac | `media.state` about what plays on the phone |
| computer to Mac | nothing on the wire: computers already send `media.state` under `media`; a Mac now reads it |
| Mac to phone or computer | `quick.request` media, only to a device whose `media.state` arrived in this session |

A phone sends its state only to a device that shows other devices' players: today a Mac, known by
`handoff_takeover_draft1`. It never sends the player of an app the person turned off in Notification apps or left out of
the notification history. A device that does not show other devices' players (Windows, Linux) ignores a `media.state` it
gets. A device never
passes on another device's state, so there are no loops: each `media.state` is about the sender's own player.

**A phone as the source.** Android reads the active media sessions with the notification access Bridgey already has.
The session that plays is the one sent; with none playing, the one that played last. `player` is the app's name,
`controls` are the commands its playback state offers, and `volume` is the phone's media volume (absent from
`controls` when the volume is fixed or the sound goes to another device). Artwork is the picture the app put in its
session, never one fetched from an address. Nothing to show is `player: "Off"` with an empty `detail`; without
notification access `player` is `"Off"` and `detail` says so. State goes out when it changes (the track, playing,
a jump in position, the volume, the controls), when a device that shows it connects, and with a heartbeat that is
answered anyway if the position has drifted two seconds or more. There is no timer. Accepted means the command was
handed to the player; what it did follows in the next `media.state`.

**A Mac as the viewer.** It keeps one state per device, moves the position on its own while `playing` is true, and shows
a command's effect at once. One command per device is on its way at a time; up to four more wait, where a newer seek
or volume replaces an older one. A refusal, or no `quick.result` within eight seconds, puts back what the device last
reported.

**Privacy.** Titles, artists, app names and artwork stay in memory. They are never logged, and never in diagnostics,
the activity history or anything an agent can ask for. A device that disconnects, turns Media off or is forgotten takes
its state with it.

Vectors: [`media-peers-v1.json`](../protocol/test-vectors/media-peers-v1.json) (written by
`protocol/tools/media_vectors.py`), read by Android (`PhoneMediaTest`) and the Mac (`MediaDevicesTests`).

### Battery (`battery.send.v1`)

Either battery-powered peer sends `battery.update` after a secure session is
established and when its battery state changes. Android uses system battery
broadcasts; macOS checks its public IOKit power-source state on connection and
while the heartbeat is active:

```json
{
  "level": 79,
  "isCharging": true
}
```

`level` is an integer from 0 through 100. Receivers reject out-of-range or
malformed values. Battery updates contain no device identifier because the
authenticated session already binds them to the paired sender.

### Clipboard (`clipboard.v1`)

`clipboard.update` remains the compatible plain-text form: its decrypted payload
is UTF-8 text. `clipboard.rich` carries versioned UTF-8 JSON:

```json
{
  "version": 1,
  "text": "example",
  "html": "<p><strong>example</strong></p>"
}
```

The combined text and HTML content is limited to 32 KiB before encryption. The
text field is mandatory and is always written as a fallback; supported clients
also write the HTML representation. Receivers reject malformed, unsupported,
empty, or oversized payloads. Each encrypted update has a unique message ID and
the current transport replies with `clipboard.ack` after the write. If local
policy disabled clipboard handling while a peer still had stale capability
state, it replies with `clipboard.rejected` and immediately resends the
encrypted `features.update`; senders time out rather than displaying an
unbounded sending state.

### Clipboard offers (`clipboard_files_draft1`)

Status: **Draft, edition only until accepted upstream.** Bridgey by Round Robin uses it between
two edition peers; upstream clients never see these messages.

This lifts the 32 KiB limit and adds images and files, the way Apple's Universal Clipboard works:
the other device learns about a copy straight away, and the data moves when someone pastes.
Small items are pushed at once, so pasting them is instant; copying a 2 GB video and never pasting
it moves only the description.

**Negotiation.** `features.update` gains the boolean key `clipboard_files_draft1` in its `features`
map. A peer sets it when Clipboard is on for that device and its local "Copy images and files"
setting is on. The messages below are used only when both peers advertise `true` and Clipboard is
available on both. A missing key means `false`. Otherwise, and with upstream or older peers, the
clients keep the behaviour above exactly: text up to 32 KiB through `clipboard.update` and
`clipboard.rich`.

Between two peers that both advertise the key:

- text whose text and HTML together fit in 32 KiB still uses `clipboard.update`/`clipboard.rich`;
- longer text, images, files, and text of any length that is marked sensitive use `clipboard.offer`.

#### `clipboard.offer`

An encrypted, replay-protected payload on the current session, like `features.update`. The outer
message has `kind`, `sessionId`, a unique `messageId`, `nonce` and `ciphertext`. The plaintext is
UTF-8 JSON of at most 40,960 bytes:

```json
{
  "version": 1,
  "offerId": "5b1f3a5e-7d0c-4f6e-9a51-0c2f6f7d1e0b",
  "createdAt": 1786550000000,
  "sensitive": false,
  "items": [
    { "index": 0, "kind": "image", "mime": "image/png", "size": 2202009,
      "sha256": "base64 of 32 bytes" },
    { "index": 1, "kind": "file", "mime": "video/mp4", "name": "video.mp4", "size": 356515840 }
  ]
}
```

| Field | Rule |
| --- | --- |
| `version` | `1` |
| `offerId` | UUID, chosen by the sender, unique per offer |
| `createdAt` | Unix milliseconds, non-negative integer |
| `sensitive` | optional boolean; receivers set Android's `EXTRA_IS_SENSITIVE` when true |
| `items` | 1 to 100 entries; `index` is the position, 0 to n-1 in order |
| `kind` | `text`, `html`, `image` or `file` |
| `mime` | 1 to 255 characters, `type/subtype`, no control characters |
| `name` | files only, 1 to 255 characters; receivers keep only the last path component |
| `size` | bytes, integer from 0 to 10 GiB |
| `sha256` | optional base64 SHA-256 of the item; required when `inline` is present |
| `inline` | optional base64 of the whole item; decoded length equals `size` and matches `sha256`. All inline items in one offer total at most 16 KiB decoded, so the frame stays well under 65,536 bytes |

An offer is either text (one `text` item, optionally followed by one `html` item that is the same
clip's HTML representation) or one or more `image`/`file` items. Mixed offers, an `html` item
without `text`, unknown kinds, duplicate offer IDs, out-of-range values and oversized payloads are
rejected. As with quick actions, a malformed or undecryptable offer is ignored without closing the
session. The receiver replies `clipboard.ack` with the offer's outer `messageId` once it has put
the offer on its clipboard, or `clipboard.rejected` (followed by `features.update`) when Clipboard
or "Copy images and files" is off locally.

A new offer, or any clipboard text, supersedes the previous offer in both directions. The receiver
cancels transfers still running for the old offer and deletes its cached items, except items it
already handed to an app (a pasted file in a draft message must stay readable; those age out with
the cache rules below). The sender stops serving the old offer.

#### `clipboard.fetch` and `clipboard.error`

When an app pastes an item that is not cached yet, the receiver asks for it:

```json
{ "version": 1, "offerId": "5b1f3a5e-...", "index": 1, "transferId": "c0ffee00-..." }
```

`clipboard.fetch` is encrypted; the receiver chooses `transferId` (a UUID) and also repeats it in
the outer message. The sender answers with one of:

- a clipboard-purpose transfer (below) using that `transferId`; or
- an encrypted `clipboard.error` with outer `transferId` and plaintext
  `{ "version": 1, "offerId", "index", "transferId", "code" }`.

| `code` | Meaning |
| --- | --- |
| `expired` | not the sender's current offer, or no such index |
| `changed` | the sender's clipboard, or the copied file, changed since the offer |
| `too_large` | the item is over a limit (for example it grew past 10 GiB) |
| `unavailable` | the sender can no longer read it (file deleted, permission gone, read error) |
| `disabled` | Clipboard or "Copy images and files" is off on the sender for this device |
| `busy` | the sender already runs 4 clipboard transfers; retry shortly |

A receiver reads a missing or unknown `code` as `unavailable`, so a code added later still ends the paste at once
(Android always did; earlier Mac builds dropped such an error, so the paste failed only at its timeout).

A sender may also send `clipboard.error` during a transfer (for example the file changed while
streaming); the receiver then discards the partial data. A fetch that gets neither a transfer nor
an error within 15 seconds, or a transfer that stalls for 30 seconds, fails locally.

#### Clipboard-purpose transfers

Clipboard data reuses the chunked file transfer messages above, marked with a purpose:

1. `files.offer` (outer `transferId`) whose encrypted payload adds `"purpose": "clipboard"`,
   `offerId` and `index` to the usual `transferId`, `name`, `mimeType` and `size`. `sha256` is
   optional here: the sender may hash while it streams, so a 2 GB file is read once.
2. The receiver checks that the item belongs to its current received offer (and, for a fetch, that
   the transfer ID is the one it asked for), that the size matches, and replies `files.accept`.
   It never shows a prompt, never requires the Files feature (Clipboard governs these), and never
   writes to Downloads or the received-files folder: data goes to an app-private clipboard cache.
3. `files.chunk` messages of at most 24 KiB, sequence from 0. As for files, Android acknowledges
   with cumulative `files.chunk.ack` and the Mac keeps at most 64 chunks unacknowledged.
4. `files.complete` repeats `transferId` in the outer message and carries the SHA-256 of all
   bytes. The receiver checks the byte count, its own hash, and the offer's `sha256` when the
   offer had one, then replies `files.complete.ack`.

Either side can stop a transfer with the existing idempotent `files.cancel`. A receiver declines an
eager push it does not need (for example the item is already being fetched) the same way.

**Eager items.** Right after an offer, the sender pushes items through the same transfer path
without waiting for a fetch: in index order, while the total of pushed items stays within its
"Send right away up to" setting (5 MB, 25 MB (default) or 100 MB; "Always ask when pasting" pushes
nothing). Inline items need no push. An app that pastes during a push waits for that push instead
of starting a second transfer.

**Receivers.** The Mac writes one `NSPasteboardItem` per item with an `NSPasteboardItemDataProvider`
for the item's types (image types, `public.utf8-plain-text` and `public.html`, or `public.file-url`
for files, pointing into its cache with the original name); the provider waits for the data and
shows progress after about 300 ms, like Universal Clipboard. Android sets `ClipData` with
`content://${applicationId}.clipboard/...` URIs from a non-exported provider that grants read
access through the clipboard, and streams a lazy item into a pipe when an app opens it. Text up to
256 KiB is fetched at once and set as plain text (Android's Binder transaction limit rules out
larger `ClipData` text); longer text is offered as a `.txt` URI.

**Caches.** Each side keeps clipboard data in an app-private cache: superseded items are deleted
(unless handed to an app), nothing is kept longer than 24 hours, and the total is capped at 2 GB
(oldest first). Clear activity and Forget device delete the cache. Cached data, names and sizes
are never logged or put in diagnostics.

### Remote input (`remote_input_draft1`)

Status: **Draft.** Lets one device (the *controller*, today an Android phone) move the pointer,
click, scroll, drag, type bounded text, press a small set of named keys and drive presentations on
another (the *host*, today a Mac). The host decides everything: it is off by default, granted per
paired device, visible while it runs, and can be stopped locally at any moment.

**Negotiation.** `features.update` gains the boolean key `remote_input_draft1`. A host sets it when
the user turned remote control on and granted it to that particular device; a missing per-device
grant means `false`, even when the global switch is on. A controller sets it when its own remote
control setting is on for that device. A controller offers remote control only when both peers
advertise `true`. A missing key means `false`. Peers that cannot inject input (a phone, today)
answer an `input.session.start` with `input.session.stop`, reason `unsupported`.

**Encryption and replay.** Every message below is AES-GCM encrypted on the current authenticated
session, like `quick.request`: outer `kind`, `sessionId`, a unique `messageId`, `nonce` and
`ciphertext`. The plaintext is UTF-8 JSON of at most 2,048 bytes with `version: 1`, the
`inputSessionId` (a UUID the controller chooses in `input.session.start`) and a positive integer
`sequence` (at most 2^53-1). Receivers do **not** put input messages into the shared outer
`messageId` window: at 120 messages a second they would push every other feature's IDs out of the
256-entry cache within two seconds. Instead, each side keeps a sequence high-water mark per input
session: the controller numbers its messages 1, 2, 3, ... starting with `input.session.start`, the
host numbers its own replies the same way, and a receiver drops any message whose sequence is not
higher than the last one it accepted. TCP keeps order, so a lower or equal sequence is a replay.
An `inputSessionId` is used once: the host remembers the last 64 ended IDs and ignores a start that
reuses one. Because the key belongs to one transport session, nothing replays across sessions.
Malformed, oversized or out-of-sequence messages are dropped and counted, never answered, and never
close the transport session.

#### Session messages

| Message | Direction | Plaintext fields (besides `version`, `inputSessionId`, `sequence`) |
| --- | --- | --- |
| `input.session.start` | controller to host | `mode`: `touchpad` or `presentation` (informational; either mode may send any input) |
| `input.session.started` | host to controller | `heartbeatSeconds` (2), `idleSeconds` (6), `limits`: `{ "motion": 120, "discrete": 20, "text": 256 }` |
| `input.session.heartbeat` | controller to host | none |
| `input.session.stop` | either | `reason` (below) |

The controller sends `input.session.heartbeat` every 2 seconds while its remote control screen is
open, even without input, and gives up if `input.session.started` does not arrive within 5 seconds.
The host ends the session after 6 seconds without a valid input message or heartbeat. One session
runs at a time on a host; the host accepts at most one `input.session.start` per second from a
device. A start from the device that already controls the host replaces its session; a start from
another device is refused with `busy`.

| `reason` | Sent by | Meaning |
| --- | --- | --- |
| `user` | controller | the person tapped Stop |
| `left_screen` | controller | the remote control screen closed or the app went to the background |
| `screen_off` | controller | the controller's screen turned off |
| `local_stop` | host | stopped on the host (its Stop button or stop shortcut) |
| `timeout` | host | 6 seconds without input or a heartbeat |
| `disabled` | host | remote control is off on the host, or not granted to this device |
| `permission_required` | host | the operating system has not allowed the host to inject input (macOS Accessibility) |
| `busy` | host | another device is controlling the host |
| `invalid` | host | the start was malformed or asked for an unknown mode |
| `unsupported` | host | this peer cannot be controlled |

A host refuses a start by sending `input.session.stop` with the start's `inputSessionId`. When the
transport session closes, both sides end the input session locally (reason `disconnected`, never
sent). Ending a session releases every mouse button the host still holds and hides the laser.

#### Input messages (controller to host)

| Message | Fields | Bounds |
| --- | --- | --- |
| `input.pointer` | `dx`, `dy` | integers, -512 to 512 each, not both 0. Relative movement in host points, already scaled for the controller's pointer speed. The controller sums movement per frame (at most 60 a second) and splits a larger move into several messages |
| `input.button` | `button`: `left`, `right` or `middle`; `action`: `down` or `up` | an `up` without a matching `down` is ignored; a held button is released when the session ends |
| `input.scroll` | `dx`, `dy`, `unit`: `pixel` (precise) or `line` | integers, not both 0; pixel -1,000 to 1,000, line -10 to 10. How far the content moves, positive right and down, so with natural scrolling the content follows the fingers |
| `input.drag` | `phase`: `start`, `move` or `end`; `dx`, `dy` with `move` | `start` presses the left button where the pointer is, `move` follows the pointer bounds, `end` releases |
| `input.text` | `text` | 1 to 256 Unicode scalar values and at most 1,024 UTF-8 bytes, no control characters (Unicode category Cc; Return and Tab are keys). Typed as text, never as shortcuts. **Never logged or stored** |
| `input.key` | `key`; optional `modifiers` | see the allowlist below |
| `input.edit` (`remote_edit_draft1`) | `action`: `copy` or `paste` | see below |
| `input.present` | `action`; `x`, `y` for the laser | see below |

**Key allowlist.** `key` is one of `left`, `right`, `up`, `down`, `return`, `escape`, `tab`,
`space`, `backspace`, `page_up`, `page_down`, `home`, `end`, `f5`, or the semantic `previous_app`
(switch to the most recent other app; macOS Command-Tab). `modifiers` may be absent, empty, or
`["shift"]`, and Shift may not combine with `previous_app`. There is no other modifier on the wire,
so a controller cannot send Command, Control or Option shortcuts. One message is one press and
release; holding a key on the controller sends repeated messages within the rate limit.

**Copy and Paste (`remote_edit_draft1`, draft).** `input.edit` copies or pastes in the host's frontmost app. The
controller names the action only, and the host picks the keys (macOS Command-C and Command-V), as it does for
`previous_app`. It is a message of its own because `input.key` and its allowlist are frozen
([protocol-v1.md](protocol-v1.md)). A host advertises `remote_edit_draft1` to a device exactly while it advertises
`remote_input_draft1` to it. A controller hides the two keys, and never sends the message, unless the host's latest map
shows the key, so an older host sees nothing new. Any other action is dropped.

**Presentation actions.** `next` and `previous` press Page Down and Page Up, like presentation
clickers. `start` plays the slideshow from the current slide in the host's frontmost presentation
app (on macOS: Keynote Option-Command-P; PowerPoint and Google Slides in a browser Command-Return;
any other app enters full screen with Control-Command-F). `end` presses Escape. `black` presses B,
which blacks out the screen in Keynote, PowerPoint and Google Slides. `laser_on` and `laser_move`
carry `x` and `y` (integers 0 to 10,000, a fraction of the display that held the pointer when the
laser turned on, origin top left) and show a dot the host draws in its own click-through overlay;
the real pointer does not move. `laser_off` hides it. The host maps these actions itself, so the
controller never chooses key codes.

**Rate limits.** Hosts apply token buckets per session and drop and count what exceeds them:
*motion* (`input.pointer`, `input.scroll`, `input.drag` move, `laser_move`) 120 messages a second;
*discrete* (`input.button`, `input.key`, `input.edit`, `input.text`, `input.drag` start and end, other
`input.present` actions) 20 messages a second; *control* (`input.session.heartbeat`,
`input.session.stop`) 10 messages a second. Each bucket holds one second's worth, so a short burst
passes. Controllers apply the same limits before sending.

#### Host obligations

- Ask the operating system for input injection rights only after the user turns remote control on,
  explaining why, and refuse sessions with `permission_required` while the right is missing.
- Show a visible indicator for the whole session, naming the controlling device, with a Stop control
  that does not need the controller, plus a local keyboard shortcut that the wire cannot send
  (macOS: Control-Option-Escape).
- Keep a private, local audit log of sessions and refused starts: device, start and end time, the
  end reason and the number of messages of each type. Never text, key names or positions.
- Clamp the pointer to the union of the displays, so it cannot leave every screen.

#### Security review

| Threat | Mitigations |
| --- | --- |
| A stolen or borrowed phone controls the Mac | Remote control is off by default and granted per paired device on the Mac; the phone must also be unlocked and paired (pinned identity). Every session shows the indicator with the device's name; the Mac user can stop it from the pill, the shortcut or Settings, and revoke the grant or Forget the device. The audit log shows who connected and when |
| Another device on the network injects or replays input | Only an authenticated session with the pinned identity key can send; payloads are AES-GCM encrypted with the session key. The per-session sequence rejects replays inside a session, the session key rejects them across sessions, and used `inputSessionId`s are not accepted again |
| Dangerous shortcuts (quit, force quit, lock, Spotlight, empty Trash, screenshots) | No modifier except Shift exists on the wire; keys come from a fixed list, and presentation actions, Copy and Paste are mapped by the host. Copy and Paste add nothing the pointer could not already do from the Edit menu, and the clipboard's content is never in a remote input message. Typed text goes through the text path, never as key codes, so it cannot trigger shortcuts |
| Keylogging-like misuse | The host injects input; it never captures or returns keystrokes, screen content or clipboard. The controller only receives session state. Typed text is never logged or stored on either side |
| A flood of input, or a stuck button | Token buckets drop excess input; buttons are released and the laser hidden on stop, timeout, disconnect and any policy change |
| Remote control left running unnoticed | A 6 second idle timeout without heartbeats; the controller stops when its screen closes, turns off or disconnects; the host's indicator stays on top of full-screen apps |

Remote control is as powerful as someone typing at the keyboard: with the pointer and text a
determined controller can reach any app. The allowlist keeps it from acting faster than the person
watching the indicator can react; the grant, the indicator, the local stop and the audit log are the
real protections. Hosts must not offer arbitrary shortcuts by default.

### Files (`files.v1`)

`files.offer` carries transfer ID, display filename, MIME type, unsigned byte
size, and SHA-256. `files.accept` selects a binary stream; `files.progress` is
advisory; `files.cancel` is idempotent; `files.complete` confirms the final hash.
Paths from a sender are never accepted. Implementations stream through bounded
buffers, enforce negotiated size limits, and delete or clearly mark partials.
A single file is at most 10 GiB, or 256 GiB between peers that show
`files_large_draft1` ([Large files](#draft-large-files-files_large_draft1)).

The current JSON transport streams encrypted 24 KiB chunks rather than a raw
binary substream. An encrypted `files.offer` contains `transferId`, `name`,
`mimeType`, `size`, and the base64-encoded SHA-256. After `files.accept`, each
`files.chunk` carries the transfer ID, a monotonically increasing sequence
number, and an independently AES-GCM-encrypted chunk. An encrypted
`files.complete` repeats the transfer ID and hash; the receiver replies with
`files.complete.ack` only after byte count and hash verification and the atomic
rename of the partial file. The macOS v1 receiver saves collision-safe names in
a user-selected directory (default `~/Downloads/Bridgey`) and removes partial
files when a transfer is interrupted.

Sending several files does not add messages. The sender keeps a local queue and
offers one file at a time; the next `files.offer` follows only after the
previous transfer completes, fails, or is cancelled. Each queued file has its
own transfer ID, so cancelling or retrying one file does not affect the others.
Waiting files never reach the receiver, which therefore applies its limits and
feature policy to every file separately.

Receivers resolve name conflicts deterministically and never overwrite an
existing file. macOS uses Finder-style numbering (`photo.jpg`, `photo 2.jpg`,
`photo 3.jpg`) and also treats a name as taken while its `.bridgey-part` file
exists. Android lets `MediaStore` choose a unique name in `Download/Bridgey`,
which appends a number such as `photo (1).jpg`.

Version 1 does not resume a partial file stream. If a connection is interrupted,
the receiver deletes its pending partial file and both clients mark the transfer
as interrupted. A user-initiated retry creates a new transfer identifier,
recomputes the digest, and sends the file again from byte zero. Between peers that
show `files_resume_draft1` the receiver keeps a verified partial and the retry
continues after it; see
[Resuming files](#draft-resuming-files-files_resume_draft1).

The Android v1 receiver writes through `MediaStore` to `Download/Bridgey` with
`IS_PENDING` set until verification, so partial files are hidden and deleted on
failure without requiring broad storage access.
Either peer can send `files.cancel` with the transfer ID. The sender stops
reading and sending chunks, while the receiver closes and deletes its partial
file. Cancellation is idempotent and leaves the authenticated session usable.
For Mac-to-Android transfers, Android sends cumulative `files.chunk.ack`
messages and macOS keeps at most 64 chunks (1.5 MiB) unacknowledged. This bounds
memory and cancellation latency without limiting throughput to one network
round trip per chunk. Between peers with `files_fast_draft1`, chunks are binary
frames of up to 1 MiB in a byte window instead; see
[Fast transfers](#draft-fast-transfers-and-the-speed-test-files_fast_draft1).
An offer repeats its transfer ID in the outer session message so a receiver
whose local file policy is disabled can return `files.rejected` without
decrypting or accepting the offer. It then resends `features.update` to repair
stale UI state on the sender.

### Notifications (`notifications.send.v1`, `notifications.dismiss.v1`)

`notifications.post` carries package, application name, opaque notification ID,
title, text, timestamp, and an optional size-bounded base64 PNG icon. Content is
sensitive and must not be logged. `source=bridgey` messages are never forwarded.
`notifications.dismiss` carries the opaque notification ID back to Android when
the user dismisses its mirrored macOS notification. `notifications.remove`
carries the same ID to macOS when the original notification disappears on
Android. Both reference payloads are encrypted, replay-protected, limited to a
512-character opaque ID, and valid only for the authenticated device session.
Clients that do not recognize these messages ignore them. Future
`notification-actions.v1` messages reference the same opaque ID and a separately
scoped, 64-character action token. A `notifications.post` may contain up to four
actions with a 64-character title and `allowsReply` flag. macOS returns
`notifications.action` with the notification ID, action token, and an optional
reply of at most 4,096 characters. Android executes only tokens retained for the
still-active source notification; arbitrary `PendingIntent` data never crosses
the transport.

Per-application forwarding filters are enforced on Android before payload
construction and are intentionally local settings rather than protocol state.
The optional macOS notification history is also local-only, off by default,
bounded to 200 items and seven days, and never synchronized to a peer.

In the current JSON transport, the notification payload is AES-GCM encrypted
and contains `packageName`, `applicationName`, `notificationId`, `title`, `text`,
and the Android post time in Unix milliseconds. Android excludes Bridgey's own
foreground notification, ongoing items, group summaries, secret notifications,
and empty content before encryption. A `CATEGORY_CALL` notification may include
`callType` with one of `incoming`, `ongoing`, `screening`, or `unknown`; calls
are the only ongoing notifications forwarded. Call controls reuse the same
scoped notification action tokens and therefore exist only when the Android
phone application supplies the corresponding `PendingIntent`.

Call cards are persistent. Once Android forwards a call, the filters above never
retract it: an update of that call which is not forwardable leaves the Mac card
as it was, and an ongoing update without `CATEGORY_CALL` (dialers built on AOSP
re-post a ringing call that way) stays a call. A call notification the phone app
replaces with a new one within 1.5 s keeps the same `notificationId`, so the Mac
updates the same card. Android sends `notifications.remove` for a call only when
the call ends (the notification is gone and, for cellular calls, the phone state
is idle; an idle state must hold for 1.5 s) and then adds `"callEnded": true` to
the reference payload. macOS removes a call card at once when `callEnded` is
true; without it (an older Android release) the card stays for 2 s and survives
if the call is posted again in that time.
The notification ID names the phone app's notification, not the call: dialers post
every call under the same notification, so consecutive calls arrive with the same
ID. macOS treats a post with another caller for a card that is waiting out those
2 s as a new call.

### Stop forwarding an app from the Mac (`notification_app_off_draft1`)

A phone advertises `notification_app_off_draft1` to a Mac while Notifications is on for that Mac. The Mac's
activity stream then offers "Stop forwarding" on an alert row, and sends `notifications.app_off` only while the
phone's latest map shows the key.

`notifications.app_off` (Mac to phone, encrypted, replay-checked) carries `{"version": 1, "requestId", "packageName"}`:
a request ID of 1 to 64 characters and the Android package name of 1 to 256 characters that the phone sent in
`notifications.post`. The phone turns that app off in its own Notification apps list, the same switch as that screen,
so no device gets it from then on, and answers `notifications.app_off.result` with
`{"version": 1, "requestId", "ok", "code"?}`. An app that is already off answers `ok: true`. When `ok` is false,
`code` is `unknown_app` (the phone has not seen that package), `notifications_off` (Notifications is off for this Mac)
or `invalid` (a payload that does not fit). A payload that fails to decrypt closes the session, as for
`notifications.dismiss`. Package names are never logged. Muting an app on the Mac is local only and sends nothing.

### Codes from messages (`sms_codes_draft1`)

Status: **Draft, edition only.** Bridgey by Round Robin shows one-time codes from text messages on
the Mac ("Code 482913 from HDFC Bank" with Copy code). The Mac finds the code; the phone marks SMS
notifications and makes Android show their text to Bridgey. Upstream peers never see any of this:
they ignore the extra fields and never receive the messages below.

**Negotiation.** `features.update` gains the boolean key `sms_codes_draft1`. Each side sets it when
notifications are on for that peer. A missing key means `false`; the `codes.*` messages go only to a
peer whose latest `features.update` showed `true`.

**Fields on `notifications.post`** (phone to Mac, inside the encrypted payload):

| Field | Type | Meaning |
| --- | --- | --- |
| `smsDefaultApp` | boolean, every notification | the notification came from the phone's default SMS app |
| `redacted` | boolean, only with `smsDefaultApp: true` | Android replaced the text with its "Sensitive notification content hidden" placeholder |

A Mac without these fields (an older phone) treats a short list of known SMS packages as SMS apps.
The Mac looks for a code only in an SMS-app notification that is not `redacted`, when its own
"Codes from messages" setting is on (off by default). It sends the text to the relay described in
`services/otp-proxy/README.md`, accepts the answer only if it appears verbatim in the message and
looks like a code (4 to 10 letters or digits, every part with a digit, an optional one or two letter
prefix such as `G-`), and otherwise, or after 2 seconds, posts the plain notification. The code
notification replaces the plain one under the same request identifier, so there is never a second
banner. Message text and codes are never logged on either side, whatever the logging settings say.

**Messages.** All are encrypted on the authenticated session like `quick.request` (outer `kind`,
`sessionId`, unique `messageId`, `nonce`, `ciphertext`; the `messageId` goes into the replay
window). The plaintext is UTF-8 JSON of at most 1,024 bytes with `version: 1`.

| Message | Direction | Fields | Meaning |
| --- | --- | --- | --- |
| `codes.status` | phone to Mac | `status`: `allowed`, `hidden` or `not_linked` | whether Android shows Bridgey the text of code messages; sent after each `features.update` with the key and whenever it changes |
| `codes.link_request` | Mac to phone | none | the Mac's "Link this phone to the Mac" button; the phone shows a notification that opens the link flow |
| `codes.advertise` | phone to Mac | `serviceUuid` (a random UUID per attempt) | start a Bluetooth LE advertisement of that 128-bit service UUID for 60 seconds |
| `codes.advertise_result` | Mac to phone | `serviceUuid`, `ok`; `reason` when not ok: `bluetooth_off`, `unauthorized`, `unsupported` or `failed` | the advertisement started, or why not |
| `codes.advertise_stop` | phone to Mac | `serviceUuid`, `linked` | stop advertising (the link was made, or the attempt ended) |

**Companion link.** Since Android 15, Android hides the text of notifications it thinks hold a code
from notification listeners it does not trust; an app with any Companion Device Manager association
is trusted. After `codes.advertise_result` with `ok: true`, the phone calls
`CompanionDeviceManager.associate` with a single-device `BluetoothLeDeviceFilter` for that service
UUID. Android shows its own dialog; when the person allows it, the phone reconnects its notification
listener (Android decides trust when a listener connects) and sends `codes.advertise_stop` with
`linked: true`. Nothing ever connects over Bluetooth. A Mac that receives `codes.advertise` while
notifications are off for that phone ignores it, and the phone gives up after 45 seconds. The
one-time fallback is `adb shell cmd appops set --user 0 <package> RECEIVE_SENSITIVE_NOTIFICATIONS allow`.

### Codes from email (`email_codes_draft1`)

Status: **Draft, edition only.** Phase 1 of [codes-from-email.md](codes-from-email.md): the Mac also
reads one-time codes from the mail notifications the phone already mirrors, from four apps only:
Gmail (`com.google.android.gm`), Outlook (`com.microsoft.office.outlook`), Proton Mail
(`ch.protonmail.android`) and Spark (`com.readdle.spark`). No new permission, account or server.

**Negotiation.** `features.update` gains the boolean key `email_codes_draft1`. The phone sets it for a
Mac while notifications and its "Also read codes in email" switch are on for that Mac; the Mac sets it
for a phone while notifications for that phone, "Codes from messages" and "Also read codes in email"
are on. It needs `sms_codes_draft1` too (it reuses `codes.status` and the companion link). A missing
or non-boolean key means `false`.

**Fields on `notifications.post`**, sent only to a Mac whose latest `features.update` showed
`email_codes_draft1: true` (every other peer gets exactly the payload it got before):

| Field | Type | Meaning |
| --- | --- | --- |
| `emailApp` | boolean | the notification came from one of the four mail apps, and is not a group summary or a call |
| `preview` | string, optional, only with `emailApp: true` | the expanded text: the big text (subject and the start of the body), with the subject in front when the big text lacks it; for messaging-style notifications the newest message. At most 600 UTF-16 units, cut only at whitespace so a code is never split. Sent only when it looks like it holds a code (the relay's pre-check). An inbox-style summary of several mails has none |
| `redacted` | boolean, now also with `emailApp: true` | Android's "Sensitive notification content hidden" placeholder replaced the text; it counts towards `codes.status` like a hidden SMS |

**On the Mac.** Mail codes are always read by the model on this Mac, even when Cloud reads text
messages; with no model downloaded, mail notifications stay plain and the Mac asks once to download
it. Before the model runs, a stricter pre-check than for SMS needs a code word near the code and
turns away promo, coupon and referral codes. The guard, the 2 second budget and the Copy code card
are the same as for SMS. Codes are ordered by the phone's post time (`timestamp`). The same code from
the same service within the card's 10 minutes (by SMS, or from two mail apps syncing one account)
shows one banner; the card lists every way it came. A newer code from the same service marks the
older one replaced. `preview` and codes are never logged.

### Find device (`find-device.v1`)

Either connected peer can send an encrypted `find.start` payload containing an
opaque `alertId`. The receiver plays a repeating local alert until either user
stops it. An encrypted `find.stop` with the same logical alert scope stops the
local sound. The receiver answers with encrypted `find.started` or
`find.stopped`, and only that acknowledgement changes the sender's displayed
state. All messages use unique message IDs and are accepted only inside an
authenticated paired session.

Android presents a separate ongoing find-device notification with a Stop
action while its alert is active. Stopping from that action, from either app,
or disconnecting stops the local alert; find-device state is never persisted
across sessions.

### Ping (`ping.v1`)

`ping.request` is a lightweight, one-shot presence alert and is intentionally
separate from Find Device. It carries an encrypted `{ "version": 1 }` payload,
uses a unique replay-protected message ID, and causes the receiving device to
play one short system sound. Android also shows a short local toast. The
receiver returns `ping.ack` with the request message ID, so the sender reports
delivery or a bounded five-second timeout instead of leaving an indefinite
status. Ping never starts a repeating sound and has no state to restore after a
disconnect.

### Calls from Mac (`calls.v1`)

macOS sends `calls.request` only when both peers advertise the `calls` feature.
Its AES-GCM encrypted JSON payload contains a single `number` string. The number is
always a JSON string: a number, `null` or any other type is answered `calls.rejected`
(before v1, a phone's `org.json` read a JSON number as text; Macs have always sent a string). The
receiver accepts only 3–15 decimal digits with an optional leading `+`; spaces,
parentheses, dots, and hyphens may be present for display formatting and are
removed before use. Letters, extensions, USSD strings, and other dial commands
are rejected. Each request has a unique replay-protected message ID and Android
accepts at most one request every three seconds.

Android answers with the same message ID using `calls.started`,
`calls.confirmation_required`, or `calls.rejected`. Confirmation mode is the
default and posts a local notification whose explicit action opens the system
dialer with `ACTION_DIAL`. Direct mode is a separate local opt-in that requires
`CALL_PHONE`; the same local call-integration opt-in requests
`READ_PHONE_STATE` and `ANSWER_PHONE_CALLS` to identify call state and execute
Answer, Decline, and Hang Up commands sent through authenticated notification
action tokens. Bridgey uses the platform telecom service and never starts a
number the platform identifies as an emergency number. It does not request
contacts or call-log access. Local feature policy is checked again immediately
before any side effect. Number content is not logged.

### Mac actions (`mac_actions_draft1`)

Status: **Draft, edition only.** A paired phone asks the Mac to lock its screen, sleep, start the
screen saver, change the volume, open an app or run a Shortcut. The phone never sends a command:
it picks one entry from a list the Mac published for it, and the Mac maps that entry to a fixed,
local operation. There is no shell, no argument and no free-form text on the wire.
Design and macOS research: [automation.md](automation.md).

**Negotiation.** `features.update` gains the boolean key `mac_actions_draft1`. The Mac sets it when
Mac actions is on for this Mac **and** granted to that phone (off by default; a missing grant is
`false`, like remote control). The phone sets it when its own Mac actions setting is on for that Mac.
`actions.*` messages go only to a peer whose latest map shows `true`; a peer receiving them while
its own key is `false` drops them (the Mac answers `actions.run` with `refused`/`not_allowed`).

**Messages.** All are AES-GCM encrypted on the current session like `quick.request` (outer `kind`,
`sessionId`, unique `messageId` in the replay window, `nonce`, `ciphertext`). The plaintext is UTF-8
JSON with `version: 1`: at most 8 KiB for `actions.catalog`, 1 KiB for the others.

| Message | Direction | Fields | Meaning |
| --- | --- | --- | --- |
| `actions.catalog` | Mac to phone | `actions` (array, at most 64), optional `volume` | what this phone may run now; sent after each `features.update` that shows the key on both sides and whenever the list, a switch, the grant or a permission changes. It replaces the previous list |
| `actions.run` | phone to Mac | `requestId` (UUID), `action` (an `id` from the catalog), `sequence`; `value` only with `volume_set` | run one entry. Not retried automatically |
| `actions.result` | Mac to phone | `requestId`, `action`, `status`: `done` or `refused`; `reason` when refused; optional `volume` | the outcome. One result per run |

A catalog entry is `{ "id": ..., "title": ... }`, with optional `blocked: "permission_required"`
when the Mac knows it cannot run the entry until the person allows something on the Mac
(Accessibility for Lock). Identifiers:

| `id` | Mac operation |
| --- | --- |
| `lock` | lock the screen (the system Lock Screen shortcut, Control-Command-Q, posted with Accessibility access) |
| `sleep` | put the Mac to sleep (IOKit `IOPMSleepSystem`) |
| `screensaver` | start the screen saver (open `ScreenSaverEngine.app`) |
| `volume_up`, `volume_down` | default output volume up or down one step (1/16, like the volume keys) |
| `volume_mute` | toggle mute on the default output |
| `volume_set` | `value`: integer 0 to 100 |
| `app:<bundle id>` | open that app with `NSWorkspace`; the bundle id must be on this Mac's list of apps for phones (`[A-Za-z0-9.-]`, at most 155 characters) |
| `shortcut:<uuid>` | run that macOS Shortcut with `/usr/bin/shortcuts run <name>` and no input; the UUID is a local handle the Mac made when the person added it, so the phone never sends a Shortcut name |

`title` is shown to the person: the app or Shortcut name (1 to 64 characters, no control
characters). Phones show their own translated titles for the fixed identifiers. `volume`, present
when volume is allowed and the default output has a settable volume, is `{ "level": 0..100,
"muted": bool }`; a result for a volume action carries the new value.

**Checks on the Mac, in order, before anything runs:** the session is the phone's current
authenticated session; the payload decodes, its `sequence` is above the session's high-water mark
for `actions` and `requestId` is a UUID; `mac_actions_draft1` is on and granted for that phone; the
identifier is in the catalog this Mac would send that phone now (unknown identifiers, apps and
Shortcuts that are no longer listed are `not_allowed`); `value` is present and valid only for
`volume_set`; the rate limit allows it. The Mac then checks the operating system permission and
runs the operation.

| `reason` | Meaning |
| --- | --- |
| `not_allowed` | Mac actions is off, not granted to this phone, this action is switched off, or the identifier is not in the list |
| `invalid` | a missing or out-of-range `value`, or a malformed request |
| `rate_limited` | over the limit below |
| `busy` | a Shortcut is still running (one at a time per Mac) |
| `permission_required` | macOS has not allowed it (Accessibility for Lock) |
| `unavailable` | the app is no longer installed, the Shortcut was deleted, or there is no output device with a volume |
| `failed` | the operation ran and reported an error, or a Shortcut ran longer than 60 seconds and was stopped |

**Rate limits** (per phone, token buckets, refused rather than queued): volume actions 10 at once,
then 5 a second; every other action 3 at once, then one every 2 seconds. A phone waits 10 seconds
for a result (70 seconds for a Shortcut), then reports "not confirmed".

**Audit.** The Mac keeps a private, local log of every run and refusal: phone, time, the
identifier and title, the outcome and reason. Never `value`. It is owner-only (`0600`), 30 days,
at most 500 entries, shown and cleared in Settings, like the remote control session log.

### Open links right away (`links_open_draft1`)

Status: **Draft, edition only.** "Open on Mac" from the phone's share sheet. The Mac sets
`links_open_draft1` in `features.update` when Links is on for that phone; it means the Mac
understands the `open` action. The phone then sends `quick.request` with `feature: "links"`,
`action: "open"` and the link as `value` (same validation as `offer`); without the key it sends
`offer`. If the Mac's own "Open links from other devices right away" setting is on (off by default), it
opens the link in the default browser and answers `quick.result` with `accepted: true` and
`opened: true`, at most one link per phone every 3 seconds. Otherwise the link is queued exactly
like `offer` (`opened: false`, declined while another link waits). Older phones ignore `opened`.

### Connection health (no wire change)

Both apps show, per paired device, how the connection is doing: the route class (same local
network, private network such as Tailscale's 100.64.0.0/10, or another network), who dialled, the
heartbeat round trip, when the link came up, the last disconnect reason, reconnect attempts since
local midnight and whether discovery sees the device now; the phone adds whether battery
optimisation is off. The round trip is measured from the existing `heartbeat.ping` and its
`heartbeat.pong`, which echoes the ping's `messageId`, so nothing new goes on the wire. The view and
its part of the diagnostics report hold no addresses, names or content: the first eight characters
of the device ID, tokens and numbers only.

### Focus and Do Not Disturb sync (`focus_sync_draft1`)

Status: **Draft, edition only.** Mirrors "quiet mode" between a phone and a Mac, each direction opt-in
on the device that changes (off by default). What each platform can read and set without private
interfaces is in [automation.md](automation.md).

**Negotiation.** `features.update` gains `focus_sync_draft1`: the peer understands `focus.state`. A
peer sends `focus.state` only when its own "share" switch is on for that peer and the peer's key is
`true`; the receiver applies it only when its own "follow" switch is on.

**Message.** `focus.state`, either direction, encrypted like `codes.*` (`messageId` in the replay
window), plaintext at most 256 bytes: `{ "version": 1, "active": bool }`. Sent once after each
`features.update` that shows the key on both sides, and whenever the state changes. A phone reports
Do Not Disturb as active for any interruption filter other than "all"; a Mac reports whether a Focus
is on. A receiver that follows sets its own quiet mode to match and does not send the resulting
change back for 10 seconds, so two devices following each other cannot loop.

### Phone camera to Mac (`camera_draft1`)

Status: **Draft, edition only.** "Take photo with OnePlus 11" on the Mac opens a full-screen camera on
the phone; the photo comes back as an ordinary file.

**Negotiation.** The phone sets `camera_draft1` when its "Take photos for another device" switch is on for
that Mac (on by default; Android asks for the camera permission the first time it is used). The
Mac sets it when it can ask (always, in builds that have the feature).

**Messages.** Encrypted like `codes.*`, plaintext at most 512 bytes, `version: 1`.

| Message | Direction | Fields | Meaning |
| --- | --- | --- | --- |
| `camera.request` | Mac to phone | `requestId` (UUID), `mode`: `photo` | ask for one photo. One open request per Mac; at most one request every 3 seconds; it expires after 2 minutes |
| `camera.status` | phone to Mac | `requestId`, `status` | `opened` (the camera is on screen), `locked` (the phone is locked: it shows "Unlock your phone to take the photo" and opens the camera after unlocking), `permission_required`, `cancelled`, `busy`, `disabled`, `sending`, `failed` |

The phone never opens the camera while it is locked or without the person tapping (Android does not
let an app start an activity from the background). The photo is sent with `files.v1` as a JPEG; its
encrypted `files.offer` payload adds `cameraRequestId`, which the Mac matches to its open request.
The phone shows the photo first, with Retake and Send: `sending` and the file follow Send, never the shutter.
The Mac saves it in the received files folder like any file and, if its "Copy photos to the
clipboard" setting is on (off by default), also puts the image on the clipboard. Older Macs ignore
the field and simply receive a file.

### Update all (`updates_draft1`)

Status: **Draft, edition only.** Each device tells the devices connected to it which version it
runs, on which channel, and where its own update stands; **Update all** on one device then asks each
connected device to update itself, and updates the device you are using last. "All" means every
device connected to the one you are using: from a phone every connected Mac, from a Mac every
connected phone and every connected Mac it is paired with (Macs pair with each other on the same
network since 0.10.0-rr.1-beta.19, and over the tailnet since phase 2 of mesh-and-codes.md). A device
allowed to may pass the run on [one step further](#update-all-one-step-further-mesh_draft1).

**Negotiation.** `features.update` gains `updates_draft1`: the device sends `updates.status` and
understands `updates.start`. Edition builds that have the feature always advertise it; whether this
device lets others start its update is a field of the status, not the key. Upstream peers and older
edition builds never advertise it, never receive these messages, and are listed as "Update this one
by hand".

**Messages.** Encrypted like `codes.*` (`messageId` in the replay window), `version: 1`. A malformed
message is dropped and the session stays.

| Message | Direction | Max plaintext | Fields |
| --- | --- | --- | --- |
| `updates.status` | either | 1,024 B | `platform` (`android` \| `macos`), `edition` (1 to 32 UTF-8 bytes, `rr` for this edition), `app` (installed version name, 1 to 64 UTF-8 bytes), `build` (installed build number, 1 to 2^53-1), `channel` (`stable` \| `beta` \| `nightly`), `state`, optional `target` (version on offer, 1 to 64 UTF-8 bytes) and `targetBuild` (1 to 2^53-1), optional `progress` (0 to 100, with `downloading`), optional `reason`, `remoteStart` (boolean), `checkedAt` (Unix ms of the last successful check, 0 for never), optional `auto` (boolean, default false), optional `busy` (string) |
| `updates.start` | either | 512 B | `requestId` (UUID), optional `retry` (boolean, default false), optional `auto` (boolean, default false) |
| `updates.result` | either | 512 B | `requestId` (echoes the start), `status` (`accepted` \| `refused`), `reason` with `refused` |

`state` is one of:

| State | Meaning | `target` | `reason` |
| --- | --- | --- | --- |
| `current` | Nothing newer was found on its channel at `checkedAt` | no | no |
| `checking` | Checking its channel feed now | no | no |
| `available` | A newer build is on offer | yes | no |
| `downloading` | Downloading it; `progress` when the size is known | yes | no |
| `ready` | Downloaded and verified, waiting to install (a countdown, or Later) | yes | no |
| `installing` | Handed to the installer; the app restarts next | yes | no |
| `needs_user` | The system needs the person at that device | yes | `confirm` (Android's install confirmation) \| `permission` (Install unknown apps is off) |
| `failed` | The last attempt stopped | when known | `check` \| `download` \| `safety` \| `installer` \| `cancelled` \| `not_applied` \| `other` |
| `manual` | This build cannot update itself (a development build, or the updater did not start) | no | no |

A receiver drops a status with an unknown `state`, `platform` or `channel`, and reads an unknown
`reason` as `other`. `not_applied` means the device handed version `target` to its installer and
started again on its old build.

`remoteStart` is the device's own "Let paired devices start updates on this device" switch (on by
default), and false when its updater cannot run.

`auto` (optional, written only when true) is the device's own "Update all devices automatically"
switch, true only while its updater can run. `busy` (optional, written only when set) says what the
person is doing on that device, so an automatic run waits: `call` (ringing or in a call), `screen_share`,
`remote_control`, `transfer` (a file or folder going either way), `phone_files` (a Mac downloading from
Phone files) or `setup` (setup or pairing on screen, Allow pairing on, or waiting for the other device to allow pairing). A receiver reads an unknown `busy` as `other`,
which still counts as busy, and drops a status whose `auto` is not a boolean or whose `busy` is not a
string. Builds without these fields ignore them.

**When a status is sent.** Once after each `features.update` that shows the key on both sides, then
whenever any field but `progress` changes, and while downloading at most once a second.

**`updates.start`** asks the receiver to update itself now from its own channel. It names no version,
URL, file or channel: the receiver checks its own feed, offers only a build newer than the installed
one, and installs only through its own checks (Android: SHA-256, package name, version code and
signing certificate; Mac: Sparkle's EdDSA signature). A downgrade is therefore impossible through
this message. The receiver answers exactly one `updates.result`:

- Dropped without an answer: wrong `version` or a `requestId` that is not a UUID, or a start from a
  peer whose latest map does not show the key.
- `refused` with `reason`: `disabled` (its switch is off), `rate_limited` (more than one start every
  30 seconds or five an hour from that device), `manual` (its updater cannot run), `not_applied`
  (the last version it tried did not apply and `retry` is not true), `busy` (its updater cannot
  start a check right now, or an `auto` start found its person busy). A sender reads an unknown
  reason as `other`.
- `accepted`: it updates. If an update is already running it carries on, and still answers
  `accepted`; a device running its own Update all keeps its own order and installs itself last.
  Progress follows as `updates.status`.

`retry: true` is set only when the person taps Retry for that device. Without it, a device whose
last attempt did not apply refuses, so a version that failed is never installed again on its own,
even when another device asks.

`auto: true` means nobody tapped Update all: the sender's "Update all devices automatically" or its
command line started the run. The receiver refuses it with `busy` while its person is busy (any of the
`busy` activities above), says which device started it ("Started automatically by Office Mac"), and
otherwise behaves as for any start. A start without `auto` is never refused for that reason. Retry is
always sent without `auto`.

**Order and results (the device running Update all).** It starts every connected peer that will
update at once, downloads its own update meanwhile, and installs its own last, after each peer has
finished, failed, or handed over to its installer (`installing`, or `needs_user`). Its own restart
waits through a 10-second countdown with **Later**; a peer that was asked installs and restarts
without asking. A peer that drops while `ready` or `installing` is restarting; when it reconnects,
its first `updates.status` decides: `build` at or above the `targetBuild` it was installing means
done, the same `build` as before means "Update didn't apply" (never retried on its own). A peer
whose current step has run for 3 minutes is marked as taking longer than usual. A connected peer that
gets no further (no new step and no more of the download) is given up on after 3 minutes of `checking`
or 10 minutes of any other step, and after 30 minutes in all; one that waits for its person after 10. The
run says so for that device and goes on, and a late success still turns its row to done. The same limits
hold for this device's own update, except while it is ready and waits for the others. A device asked to
update installs without asking for the same 30 minutes. In an automatic run
the countdown is 60 seconds. In any run, the device's own restart waits while any connected device
reports `busy` (a call above all): a countdown in progress stops, and starts again from the beginning
once nobody is busy (looked at every 5 minutes in an automatic run).

**Automatic runs (Update all devices automatically).** These rules live in each app
(`AutoUpdate.kt`, `AutoUpdate.swift`); the wire only carries `auto` and `busy`. A device with the
setting on starts Update all by itself when its own check finds a newer build. Only one device starts
when several find it: the one with the lowest device ID among itself and the connected devices whose
status shows `auto`. The others wait for its `updates.start`; one that still has its own update after
15 minutes starts its own run. The lowest one also runs for a connected device with `auto` that reports
a newer build (`available`, `downloading` or `ready`) and allows remote starts. A device never starts a
run while one is going, or within 10 minutes of accepting another device's start while that update is
under way. An automatic run also asks each device that reported `current` from a check older than the
moment this device found the build to check again (a target with no known version).

#### Update all, one step further (`mesh_draft1`)

Status: **Draft, edition only.** The design is in [mesh-and-codes.md](mesh-and-codes.md#45-update-all-without-a-hub).
`features.update` gains `mesh_draft1`, always on: the device reads two more optional fields of `updates.start`.

| Field | Meaning |
| --- | --- |
| `runId` | UUID of the run, the same on every device it reaches. Anything else reads as absent |
| `forward` | `true` from the device that started the run. Read only with a `runId`; anything but `true` is false |

A bad value never drops the message: the device still updates itself. Both are sent only to a peer that shows the key.
Retry sends neither.

- A device that accepts a start with `forward: true` passes the run on only if **Can also update my other devices** is on
  there for the sender. It is off by default, and never available for a server, a guest or a device paired by an invite.
- Passing on means one `updates.start` with the same `runId`, without `forward`, to each of its own connected peers that
  has something to update, never back to the sender. Those peers never pass it on.
- It starts its own update at the same time, and follows the devices it asked in a run of its own, with a result for each.
- A `runId` seen in the last hour (at most 64 are kept) is answered `accepted`: nothing starts twice, nothing is passed on.
- Everything else is as before for every start: the receiver's own switch, the rate limits, `busy`, `not_applied`, and an
  install only through its own signed updater.
- "Started by" names the authenticated sender. The device behind it is named only if it sent the same `runId` itself.

### Phone screen to Mac (`screen_draft1`)

Status: **Draft, edition only, view only.** The Mac shows the phone's screen in a window. The phone
captures with Android's MediaProjection after the person confirms in the system dialog, encodes H.264
in hardware and streams it over the existing encrypted session. Control (touching the phone from the
Mac) is a separate key on top of this stream, [`phone_control_draft1`](#mac-controls-the-phone-phone_control_draft1);
the decisions are in [screen-control-decision.md](screen-control-decision.md). Why the
stream shares the session instead of using a second connection, how it adapts to the link and what it
measured: [screen-sharing.md](screen-sharing.md).

An iPhone or iPad is the same kind of source to a computer: it sets the key while Share this screen is on for that device and sends
the messages below as a phone does, with no `mode`, no control object and never `phone_control_draft1`, because iOS lets no
app put touches into another. To an Android phone it is a source of `screen_control_draft1`, with `control` `false` and
no `inputHost`. How it captures and why its broadcast extension has a session of its own: [ios.md](ios.md).

**Negotiation.** `features.update` gains the boolean key `screen_draft1`. The phone sets it when
"Share screen with other devices" is on for that Mac (off by default; a global switch with per-Mac choices, like
the phone's other features). The Mac sets it when its "Show phone screens" switch is on (off by
default; one switch for every phone). The grant per device lives on the phone because the phone's
content is what is shared, as remote control's grant lives on the Mac it controls; the Mac's switch
only decides whether it will display streams at all. `screen.*` messages go only to a peer whose latest map shows `true`.
A receiver whose own switch is off answers `screen.request` with `screen.status` `disabled` and
`screen.start` with `screen.stop` `disabled`, and drops every other `screen.*` message.

**Asking and answering.** Both are encrypted like `camera.*` (outer `kind`, `sessionId`, a unique
`messageId` in the replay window, `nonce`, `ciphertext`), plaintext at most 512 bytes, `version: 1`.

| Message | Direction | Fields | Meaning |
| --- | --- | --- | --- |
| `screen.request` | Mac to phone | `requestId` (UUID) | "Phone screen" on the Mac. One open request per phone, at most one every 3 seconds; it expires after 2 minutes |
| `screen.status` | phone to Mac | `requestId`, `status`; optional `needs` with `waiting` | `waiting` (the phone shows "MacBook Air wants to see your screen", with the Mac's name, and waits for the person to tap and confirm), `declined` (the person said no in Android's dialog), `busy` (the phone already shares with another Mac), `disabled`, `failed`. `needs` (unattended access, below): `accessibility`, `android_11` or `unlock`, why a Mac allowed without asking still waits for someone on the phone. The Mac ignores `needs` with another status and ignores a value it does not know |

Android does not let an app start capture, or open an activity, from the background, and asks for
consent before every capture (each time on Android 14 and later). So a request ends with the
person tapping on the phone; the stream itself then starts with `screen.start` carrying the
`requestId`. The phone can also start sharing on its own (its device screen or the Quick Settings
tile), with no `requestId`; the Mac then opens the window if its switch is on.

**Unattended access** ([decision](screen-control-decision.md), 26 Nov). A Mac whose phone control
grant on the phone is Allow without asking (its own choice, or Default while the phone's Unattended
access switch is on) gets no Bridgey question. With the phone unlocked and its screen on, on Android
11 and later, with Bridgey control (the accessibility service below) connected, the phone answers no
`screen.status` and starts at once a share of accessibility screenshots: `screen.start` with the
`requestId` and `mode` `screenshots`, `fps` 3, a start bit rate of 1.5 Mb/s (never above 3 Mb/s), and the
whole display (control-capable as below). Nothing is captured until Bridgey control's bar "MacBook Air is
viewing this phone", with Stop, is on the screen; if it cannot be shown, the Mac hears `failed`, and if it
goes later the share ends. Each screenshot (`AccessibilityService.takeScreenshot`, at most one every
340 ms, one at a time) is drawn onto the hardware encoder's surface where Android would mirror the
display, so frames, pacing, acks and control are exactly as for video. Android refuses screenshots
asked for within 333 ms of each other; the phone backs off by 60 ms each time (up to one more
interval), gives up after five other failures in a row or when the capability or the display goes,
and treats a screenshot unanswered after 1 second as a failure. The sharing notification says it
sends screenshots and offers Use video: Android's consent dialog, then a new video stream (no
`requestId`) that replaces this one; if video cannot start, the screenshots go on. Without Android 11,
Bridgey control or an unlocked screen, the request is asked as above and `waiting` carries `needs`
(`android_11`, `accessibility` or `unlock`) so the Mac can say what the phone needs. With `unlock`, the
open request starts its screenshot share by itself once the phone is unlocked, if the Mac is still
allowed then, so the Mac waits rather than asking again: Android's "user present" counts as unlocked even
while the keyguard still reads locked for a moment, and while the screen is on at the lock screen the
phone looks again every half second until the request expires. A Mac on Ask each time or Off is asked as above.
Lowering access ends a screenshot share at once with `screen.stop` `disabled`: the Mac set to Ask each
time or Off, Unattended access turned off for a Mac on Default, Share screen with other devices turned off, or the
device found to be an agent. A video share the person approved stays. Share screen with other devices turned on
by settings sync from a Mac (Show phone screens) never allows unattended viewing: shares are asked on
the phone until it is turned on there, and it cannot be turned on while a Mac controls the phone.

**Stream messages.** Encrypted on the current session like remote input: the JSON ones have outer
`kind`, `sessionId`, a unique `messageId`, `nonce` and `ciphertext`; `screen.frame` has only `kind`,
`sessionId`, `nonce` and `ciphertext`. None of them enters the shared `messageId` window, because 30
frames a second would push every other feature's IDs out of it. Instead each side numbers its own
messages of a stream 1, 2, 3, ... (the phone from `screen.start`, the Mac from `screen.started` or the
refusing `screen.stop`), JSON and frames alike, and a receiver drops any message whose `sequence` is
not higher than the last one it accepted from that side for that stream. A `streamId` is chosen by the
phone and used once; the Mac remembers the last 16 ended stream IDs and ignores a start that reuses
one. Malformed, out-of-sequence or undecryptable messages are dropped and counted, never answered,
and never close the transport session. JSON plaintext is UTF-8, `version: 1`, at most 1,024 bytes for
`screen.start` and 512 for the others.

| Message | Direction | Fields (besides `version`, `streamId`, `sequence`) | Meaning |
| --- | --- | --- | --- |
| `screen.start` | phone to Mac | optional `requestId`; `codec`: `h264`; `width`, `height` (even integers, 16 to 4,096); `fps` (1 to 60); `bitrate` (bits a second, 100,000 to 50,000,000); optional `mode`: `screenshots` (unattended access: accessibility screenshots, about 3 a second; absent means video, and any other value reads as video) | a new stream. Its first frame is a key frame |
| `screen.started` | Mac to phone | none | the window is open; frames may follow. The phone gives up after 5 seconds without it |
| `screen.frame` | phone to Mac | binary, below | one part of one encoded frame |
| `screen.ack` | Mac to phone | `frame` (1 to 2^32-1), `decodeMs` (0 to 60,000); optional `keyframe`: `true` | the newest frame the Mac has received completely and decoded (or dropped while waiting for a key frame, with `decodeMs` 0), and how long decoding took. `keyframe` asks for a key frame after a frame was lost or failed to decode (at most one a second) |
| `screen.stats` | phone to Mac | `latencyMs`, `rttMs` (0 to 60,000), `bitrate`, `sentBitrate` (0 to 50,000,000), `fps` (0 to 120), `dropped` (0 to 1,000) | once a second: the phone's latency estimate, its round trip, its target and measured bit rate, frames sent and dropped in the last second. Shown in the Mac window |
| `screen.stop` | either | `reason` | ends the stream (below) |

| `reason` | Sent by | Meaning |
| --- | --- | --- |
| `user` | phone | the person tapped Stop (notification, tile or app) |
| `closed` | Mac | the person closed the window or chose Stop |
| `ended` | phone | Android ended the capture (the status bar Stop, another app capturing, the shared app closed) |
| `screen_off` | phone | the phone's screen turned off or locked |
| `disabled` | either | the switch is off on this side |
| `invalid` | Mac | the start was malformed, or asked for a codec or size the Mac cannot decode |
| `timeout` | either | the phone got no `screen.started` within 5 seconds or no `screen.ack` for 6 seconds while frames were outstanding; the Mac got no frame or `screen.stats` for 6 seconds |
| `failed` | either | the encoder, the capture or the decoder failed |

An unknown `reason` reads as `failed`. When the transport session closes, both sides end the stream
locally (reason `disconnected`, never sent). One stream at a time per phone (a second Mac's request
gets `busy`); a Mac may show several phones, each in its own window.

**Frames.** The plaintext of `screen.frame` is a 40-byte header followed by 1 to 32,768 bytes of
H.264 Annex B data (at most 32,808 bytes; the encrypted frame stays well under the 65,536-byte frame
limit). Integers are big-endian.

| Bytes | Field | Rule |
| --- | --- | --- |
| 0 | version | `1` |
| 1 | flags | bit 0 key frame (IDR), bit 1 the frame starts with its SPS and PPS, bit 2 last part of the frame; other bits are sent as 0 and ignored |
| 2 to 3 | part | 0 to 63, the index of this part within the frame |
| 4 to 19 | stream ID | the 16 bytes of the `streamId` UUID |
| 20 to 27 | sequence | 1 to 2^53-1, the phone's stream sequence above |
| 28 to 31 | frame | 1 to 2^32-1; increases from one frame to the next |
| 32 to 39 | capture time | 0 to 2^63-1 microseconds on the phone's monotonic clock (a signed 64-bit value; a set top bit is rejected); only differences mean anything |

A frame is one H.264 access unit, split into parts sent in order 0, 1, 2, ...; part 0 starts with an
Annex B start code. Every key frame carries the current SPS and PPS at its start (flag bit 1), so it
can be decoded on its own and a size change (rotation) needs no separate message. B-frames are not
used, so frames are decoded and shown in the order they arrive. The Mac drops an unfinished frame when
a part of a later frame arrives, and drops frames until the next key frame after a lost or undecodable
one. Frames over 64 parts (2 MiB) are dropped. Windows, Linux and the iPhone read the size in each SPS, before cropping, and
end the stream with `failed` when a side is over the longer announced side (or 1,920 if that is more) by more than 64.

**Pacing (phone).** The phone sends a frame only while at most 6 frames and at most
max(64 KiB, 250 ms at the current bit rate) are sent and not yet acknowledged. A frame that does not
fit is dropped, along with every following frame up to the next key frame, which the phone requests
from the encoder at once; then it lowers the bit rate. One exception keeps a stream from stalling:
when nothing is unacknowledged, a key frame is always sent, whatever its size. The Mac acknowledges
every frame it receives completely, including frames it drops while waiting for a key frame, so the
phone's count of unacknowledged frames always drains. This keeps at most a quarter of a second of
video queued in the socket, so clipboard, notifications and acknowledgements wait behind one part at
most. The bit rate goes down by a quarter when frames are dropped or the round trip grows 80 ms over
its minimum (at most every 500 ms), and up by 15 percent after 2 seconds without either, between
300 kb/s and 8 Mb/s.

**Security.**

| Threat | Mitigations |
| --- | --- |
| The Mac watches the phone without the person knowing | Both switches are off by default. Every video stream needs the person's confirmation in Android's own dialog on the phone, every time; only a Mac allowed without asking gets screenshots without it (unattended access), and never an agent or server. While a share runs, the phone shows a persistent "Your screen is being shared with MacBook Air" notification (the Mac's name) with Stop, and Android 15 and later add the status bar indicator to video; an unattended share also shows Bridgey control's bar "MacBook Air is viewing this phone" with Stop, which needs no notification permission. The phone stops when its screen turns off |
| Sensitive content on screen | Android 15 and later hide one-time codes and other sensitive notification content during capture; secure windows (banking apps, passwords, FLAG_SECURE) appear black. The Mac never saves, records or forwards frames; nothing is written to disk |
| Another device on the network watches or injects frames | Frames are AES-GCM encrypted with the session key of the authenticated, pinned peer. The per-stream sequence and the stream ID in each header reject replays and splicing between streams; the session key rejects them across sessions |
| A flood of frames or huge frames | Parts are at most 32 KiB, frames at most 64 parts, and the Mac keeps one unfinished frame. Frames go only to a Mac whose switch is on; the Mac stops a stream with no traffic for 6 seconds |
| Sharing left running unnoticed | The notification stays until the stream ends; Stop on either side, a locked screen, a disconnect or switching the feature off ends it |
### Mac screen to phone (`screen_control_draft1`)

Status: **Draft, edition only.** The phone shows a Mac's screen and, when the Mac allows it, controls
that screen with absolute positions on the shared display. It is the first native use of the shared
contract in [screen-control-core.md](screen-control-core.md) (`bridgey-screen-control-draft1`,
`rust/proto/src/screen_control.rs`); the decisions behind it are in
[screen-control-decision.md](screen-control-decision.md). Old peers keep `screen_draft1` (the phone's
screen on the Mac) and `remote_input_draft1` (the touchpad) exactly as they are; nothing below changes
them. The other direction, the Mac controlling the phone, runs inside the phone's `screen_draft1` stream with its own key,
[`phone_control_draft1`](#mac-controls-the-phone-phone_control_draft1).

The *source* is the device whose screen is shown (the Mac today) and the *viewer* the device that shows
it and may control it (the phone today).

**Negotiation and grants.** `features.update` gains the boolean key `screen_control_draft1`. The viewer
sets it while its "See Mac screens" switch is on for that Mac (the source is the gate, so it is on by default on
installs from before off-until-chosen; a new install turns it on in Settings > Remote control). The source sets
it, per paired device, only while that device has a screen grant on the source:

| Grant on the source | Meaning |
| --- | --- |
| Default | No choice made for this device: it follows the source's Unattended access switch (on by default since 26 Nov), Allow without asking while it is on, Off while it is off |
| Off | The key is `false` for that device |
| Ask each time | Every request shows a prompt on the source ("Pixel 9 wants to see this screen", Allow and Don't allow). Nothing starts until the person at the source allows it |
| Allow without asking | A persistent unattended grant. Requests start without a prompt |

Servers and agents (the `bridgey` command, devices paired over the tailnet until trusted) always read
as Off, whatever the switch or a stored choice says. Raising a grant is refused while anything controls
the source, and so is turning Unattended access on or setting a device back to Default when that raises
it ([decision](screen-control-decision.md)).

Grants and the Unattended access switch live in the source's own private storage (on the Mac a `0600`
file in its support folder, next to the pairing file), separate from pairing and from settings sync.
They are never synced, never sent to another device and bound to the device's pinned identity key: a
device that pairs again with a different key has no choice of its own and reads as Default. Forgetting
a device removes its grant. A grant file that cannot be read turns the switch off and grants nothing.

Viewing and control are separate permissions. Viewing needs the screen grant above. Control additionally
needs the source's existing remote control permission for that device (on the Mac: Remote control on,
and the phone allowed in "Phones allowed to control this Mac") and the operating system's own permission
to inject input (macOS Accessibility). Seeing the screen never implies control, and control starts only
when the viewer asks for it during a stream.

No grant bypasses the operating system. The Mac needs Screen Recording for the real display; Bridgey
asks macOS for it only when the person changes a device's grant from Off in Settings, never for a request
from a device. Without it the source answers `permission`.

**Encryption and replay.** Every message is AES-GCM encrypted on the current authenticated session.
`display.request` and `display.status` carry a unique `messageId` in the shared replay window, like
`screen.request`. The stream messages do not enter that window (30 frames a second would push every
other feature's IDs out of it): `display.start`, `display.started`, `display.ack`, `display.stats`,
`display.geometry`, `display.control` and `display.stop` carry a unique `messageId` and the sender's
per-stream `sequence` (1, 2, 3, ..., counted separately on each side, the source from `display.start`,
the viewer from `display.started`, JSON and frames alike on the source side); a receiver drops any of
them whose `sequence` is not higher than the last one it accepted from that side for that stream.
`display.frame` has only `sessionId`, `nonce` and `ciphertext`; its header carries the sequence.
`display.input` is the shared contract's input packet and uses that packet's own `seq`. Malformed,
out-of-sequence or undecryptable messages are dropped and counted, never answered, and never close the
transport session. JSON plaintext is UTF-8 with `version: 1`.

**Asking.**

| Message | Direction | Fields | Meaning |
| --- | --- | --- | --- |
| `display.request` | viewer to source | `requestId` (UUID); `capabilities` (the viewer's contract capabilities, below) | "See screen" on the phone. At most 1,024 bytes. One open request per viewer, at most one every 3 seconds; it expires after 2 minutes |
| `display.status` | source to viewer | `requestId`, `status` | `waiting` (the source shows its prompt), `declined` (the person said no, or the prompt expired), `busy` (another device is viewing), `disabled` (no grant for this device), `permission` (the operating system does not allow capture; on the Mac, Screen Recording), `locked` (the source is locked), `failed`. At most 512 bytes. The viewer drops an unknown status |

A request from a device whose stream is running ends that stream first; the new request then goes
through the grant rules again, so in Ask each time mode it asks again. A request never resumes an older
stream.

**Stream messages.** The source chooses a `streamId` (UUID) and uses it once; the viewer remembers the
last 16 ended stream IDs and ignores a start that reuses one.

| Message | Direction | Fields (besides `version`, `streamId`, `sequence`) | Meaning |
| --- | --- | --- | --- |
| `display.start` | source to viewer | `requestId`; `codec`: `h264`; `fps` (1 to 60); `bitrate` (100,000 to 50,000,000); `stream` and `transport` (contract counters, 1 to 2^53-1, issued by the source); `geometry` (below); `capabilities` (the source's contract capabilities); `control` (boolean: control may be asked for now); optional `displayName` (at most 64 UTF-8 bytes) | A new stream answering the request. At most 2,048 bytes. Its first frame is a key frame |
| `display.started` | viewer to source | none | The viewer is showing the stream; frames may follow. The source gives up after 5 seconds without it |
| `display.frame` | source to viewer | binary, the `screen.frame` layout | One part of one encoded frame |
| `display.ack` | viewer to source | `frame`, `decodeMs`; optional `keyframe`: `true` | As `screen.ack`, in the other direction |
| `display.stats` | source to viewer | `latencyMs`, `rttMs`, `bitrate`, `sentBitrate`, `fps`, `dropped` | As `screen.stats`, once a second |
| `display.geometry` | source to viewer | `geometry` | The shared display changed size or scale: a new geometry generation. Frames of the new size start with a key frame carrying its SPS and PPS |
| `display.control` | either | viewer: `action`: `begin` or `end`. Source: `state`: `active`, `ended` or `refused`; with `active`: `session` (1 to 2^53-1) and `input` (the negotiated input capabilities); with `ended` or `refused`: `reason` | Control during a stream (below) |
| `display.input` | viewer to source | the contract input packet (below) | Input for the active control session. At most 2,048 bytes |
| `display.stop` | either | `reason` | Ends the stream, and any control with it |

The other JSON stream messages are at most 512 bytes.

| `display.stop` reason | Sent by | Meaning |
| --- | --- | --- |
| `user` | viewer | the person tapped Stop |
| `left_screen` | viewer | the viewer's screen closed or went to the background |
| `screen_off` | viewer | the viewer's screen turned off |
| `local_stop` | source | stopped on the source (Stop in its indicator, its stop shortcut or Settings) |
| `disabled` | source | the grant was turned off |
| `permission` | source | the capture permission went away |
| `locked` | source | the source locked or switched user |
| `source_changed` | source | the shared display went away or was replaced |
| `invalid` | either | a malformed start or stream |
| `timeout` | either | no `display.started` within 5 seconds, no `display.ack` for 6 seconds while frames were outstanding, or no frame or `display.stats` for 6 seconds |
| `failed` | either | capture, encoder or decoder failure |

An unknown `reason` reads as `failed`. When the transport session closes, both sides end the stream
locally (`disconnected`, never sent). A reconnect never resumes a stopped or disconnected stream; the
person asks again. One stream at a time per source.

**Frames and pacing.** `display.frame` uses the `screen.frame` plaintext unchanged (40-byte header, H.264
Annex B, parts of at most 32,768 bytes, at most 64 parts, every key frame starting with SPS and PPS, no
B-frames). The source paces exactly as the phone does for `screen_draft1`: at most 6 frames and at most
max(64 KiB, 250 ms at the current bit rate) unacknowledged, dropping until the next key frame when a
frame does not fit, the bit rate down by a quarter on a drop or a round trip 80 ms over its minimum and
up by 15 percent after 2 calm seconds, between 300 kb/s and 8 Mb/s. The viewer acknowledges every frame
it receives completely, including frames it drops while waiting for a key frame. The long side of the
stream is at most 1,920 pixels.

**Capabilities.** `capabilities` is the contract's `Capabilities` object (`v: 1`, `screenSource`,
`screenViewer`, `fullDisplaySource`, `h264Encode`, `h264Decode`, `inputHost`, `inputController`,
`captureRequiresPrompt`, `captureRestoreSupported`; missing flags are false, unknown flags ignored, any
other `v` rejected). They describe support, never permission. Today the Mac sends `screenSource`,
`fullDisplaySource`, `h264Encode`, `captureRestoreSupported` and `inputHost` pointer, keys and text; the
phone sends `screenViewer`, `h264Decode` and `inputController` pointer, keys and text. Control uses
`Capabilities.negotiated_input` of the two.

**Geometry.** `geometry` is the contract's `Geometry` object: `generation` (1 to 2^53-1, increases on
every change), `source` (the source's display, 1 to 2^53-1; on the Mac the `CGDirectDisplayID`),
`kind` (`display`; a window is never shared here), `width` and `height` (the captured pixels, 1 to
32,768 each, at most 67,108,864 in total; even, the size of the stream). The source picks the display
(Settings on the Mac, the main display by default) and maps it; the viewer never names a display.

The captured size keeps the display's aspect ratio with the long side at most 1,920 pixels:
`s = min(1, 1920 / max(nativeWidth, nativeHeight))`, `width = max(16, floor(nativeWidth * s / 2) * 2)`,
and the same for the height, where the native size is the display's size in pixels (its point size times
its scale on a Retina display).

The viewer shows the stream letterboxed: with a view of `vw` by `vh` pixels, `k = min(vw / width, vh /
height)`, the picture is `width * k` by `height * k`, centred. A touch at `(tx, ty)` becomes
`x = (tx - left) / (width * k)` and `y = (ty - top) / (height * k)`; a touch outside `[0, 1]` on either
axis is on the letterbox and sends nothing. Rotating the viewer only changes `vw` and `vh`.

The source maps a validated packet position to its display: the contract's `Geometry.pixel` gives the
captured pixel `(px, py)` = `(round(x * (width - 1)), round(y * (height - 1)))`, and the Mac posts the
event at `originX + (px + 0.5) * boundsWidth / width`, `originY + (py + 0.5) * boundsHeight / height`
in global display points (Quartz: origin at the top left of the main display, y down, negative on a
display left of or above it). The scale cancels out, and a point can never land outside the selected
display.

**Control.** While a stream runs and `display.start` (or a later `display.control`) said control may be
asked for, the viewer sends `display.control` `begin`. The source checks the control permission, the
operating system permission, that it is unlocked and that no other device is controlling it (touchpad
included), then begins a contract session (`HostSession.begin`) bound to this stream, this transport and
the current geometry, and answers `active` with the session number and the negotiated input. Otherwise
it answers `refused` with a reason. Either side ends control without ending the stream: the viewer with
`display.control` `end` (or a contract `stop` packet), the source with `ended` and a reason.

| Control `reason` | Meaning |
| --- | --- |
| `user` | the viewer ended control |
| `local_stop` | stopped on the source |
| `disabled` | the control permission for this device is off |
| `permission` | the operating system does not allow input (macOS Accessibility) |
| `locked` | the source is locked |
| `busy` | another device is controlling the source |
| `focus` | typing was refused because the focused window is not on the shared display |
| `timeout` | 6 seconds without valid input or a heartbeat |
| `rate` | a key or button transition over the rate limit |
| `invalid` | a sequence gap, an invalid transition, input on an old geometry while something was held, or a malformed packet |
| `source_changed` | the shared display was replaced |
| `failed` | anything else |

An unknown reason reads as `failed`.

`display.input` carries exactly the contract's input packet, as in
[`screen-control-v1.json`](../rust/proto/test-vectors/screen-control-v1.json): `v`, `session`, `transport`,
`connection`, `stream`, `geometry`, `seq`, `input`. `session` comes from `active`, `transport` and
`stream` from `display.start`, `geometry` is the generation the viewer acknowledged, and `seq` counts
1, 2, 3, ... within the control session. `connection` is the 16 bytes
`HMAC-SHA256(session key, UTF-8 "bridgey-screen-control-connection-v1" || 0x00 || UTF-8 sessionId)[0..16]`,
computed by both sides from the current session's AES key and session ID. Every session has a fresh
key, so the nonce is never reused across sessions or after a restart; the source compares it with its
own value and the packet cannot name its own sender.

The first packet is `geometry_ack` for the current generation; input is refused until it arrives. After
`display.geometry` the viewer drops every input it has not sent yet, resets its gestures (the source has
already released held buttons and keys) and acknowledges the new generation before sending more.
Pointer, button and scroll positions are fractions of the full captured display (`x`, `y` in `[0, 1]`,
after the letterbox is removed). The viewer coalesces pointer motion before assigning `seq`, never drops
a key or button transition it has numbered, keeps within 120 motion, 20 discrete and 10 control packets
a second, and sends `heartbeat` every 2 seconds while control is on. `stop` ends control and is never
rate limited.

On the Mac, keys are the contract's named keys without Control, Option and Command (a packet with one of
those ends control as `invalid`); `text` is typed as text, never as shortcuts; key and text input need
the focused window on the shared display (with more than one display), otherwise control ends as
`focus`. The source applies every release the contract returns before injecting anything else. Stop on
either end, a geometry change, a disconnect, permission loss, a lock or a grant change drops pending
input and releases held buttons and keys.

**Visible on both ends.** While a stream runs the Mac shows "Pixel 9 is viewing this screen" (or
"viewing and controlling") in its indicator at the top of the screen, with Stop, and the stop shortcut
(Control-Option-Escape) works too; the menu bar icon changes. The phone shows which Mac it is viewing,
whether it is controlling, and Stop. Leaving the phone's viewer stops the stream.

**Security.**

| Threat | Mitigations |
| --- | --- |
| A paired phone watches the Mac without the person knowing | Unattended access (on by default) lets the person's own paired devices watch without a prompt; it can be turned off, and each device can be set to Off or Ask each time. Servers and agents never get it. The indicator names the viewer for the whole stream, with Stop on the Mac and the stop shortcut. Locking the Mac ends it |
| The phone answers the Mac's own prompt with remote control | While any remote control session runs, the prompt's Allow does nothing; the person stops remote control first |
| A grant outlives its device or travels | Grants are local files bound to the pinned key, never synced or sent, removed with the device |
| Control without consent | Control needs its own permission, the operating system's permission, a running stream and an explicit `begin`; it ends on Stop, lock, permission or grant changes |
| Input lands on the wrong display or the letterbox | Positions are fractions of the acknowledged geometry; the viewer sends nothing for the letterbox, the source rejects anything outside `[0, 1]` and maps it onto the selected display only. A geometry change blocks input until it is acknowledged |
| Replayed or spliced input | The packet binds session, transport, the connection nonce, stream and geometry; the contract sequence rejects replays and gaps; the session key rejects them across sessions |
| A flood of frames or input | Frames follow the `screen_draft1` limits; input follows the contract's rate limits, and a numbered key or button over the limit ends control rather than sticking |
| Typing outside what the viewer sees | Key and text input need the focused window on the shared display; no modifier other than Shift exists on the Mac |
| Screen content kept | Neither side saves, records or forwards frames |

### Mac controls the phone (`phone_control_draft1`)

Status: **Draft, edition only.** Inside a running `screen_draft1` stream (the phone's screen on the Mac),
the Mac may control the phone: taps, drags, scrolling, Back, Home, Recents and, on Android 13 and later,
typing. It is the second native use of the shared contract in [screen-control-core.md](screen-control-core.md)
(`bridgey-screen-control-draft1`): here the phone is the source and input host, and the Mac the viewer and
controller. The decisions behind it are in [screen-control-decision.md](screen-control-decision.md). A peer
without the key keeps the view-only stream exactly as above.

**Negotiation and grants.** `features.update` gains the boolean key `phone_control_draft1`. The Mac sets it
while Show phone screens is on: it is the controller and grants nothing. The phone sets it for a Mac only
while Share screen with other devices is on for that Mac and the Mac has a phone control grant on the phone:

| Grant on the phone | Meaning |
| --- | --- |
| Default | No choice made for this Mac: it follows the phone's Unattended access switch (on by default since 26 Nov), Allow without asking while it is on, Off while it is off |
| Off | The key is `false` for that Mac |
| Ask each time | Every control request shows a prompt on the phone ("MacBook Air wants to control this phone", Allow and Don't allow). Nothing is injected until the person allows it |
| Allow without asking | A persistent unattended grant. Control starts without a prompt, and a request to see the screen skips Bridgey's question (unattended access, "Phone screen to Mac" above) |

Grants and the Unattended access switch live in the phone's own private storage (a file outside Android
backup), separate from pairing and from settings sync. They are never synced, never sent to another device
and bound to the Mac's pinned identity key: a Mac that pairs again with a different key has no choice of its
own and reads as Default. Forgetting a Mac removes its grant. A grant file that cannot be read turns the
switch off and grants nothing. Seeing the screen never implies control. Agent devices and servers never get a
grant, whatever the switch says, and the phone never advertises the key to them. Raising a grant, turning
the switch on, or setting a Mac back to Default when that raises it is refused while a Mac controls the phone.

No grant bypasses Android. Each video share still needs Android's capture consent, and control needs
Bridgey's accessibility service ("Bridgey control"), which the person turns on in Android's accessibility
settings. The service can perform gestures and global actions, on Android 13 and later act as an
accessibility input method, and on Android 11 and later take screenshots, used only for an unattended share
with a Mac allowed without asking. It never reads window content (`canRetrieveWindowContent` is off), never
reads accessibility trees, never writes the clipboard and never uses ADB.

Every message below goes only to a peer whose latest map shows both `screen_draft1` and `phone_control_draft1`.

**A control-capable stream.** When the phone starts a share with a Mac that shows the key and has a grant
(not Off), it asks Android for full-display capture (`MediaProjectionConfig.createConfigForDefaultDisplay()`
on Android 14 and later; earlier versions always capture the whole display), because gestures land on the
whole display and a single app's picture cannot be mapped onto it. Its `screen.start` then carries a
`control` object. With no grant, or with a Mac that does not show the key, the share is view only, Android
keeps its normal choice of one app or the whole screen, and `screen.start` has no `control`. A Mac that does
not know the key ignores the field (unknown fields are ignored); a Mac that finds it malformed treats the
stream as view only.

| `control` field | Rule |
| --- | --- |
| `stream`, `transport` | contract counters, 1 to 2^53-1, issued by the phone for this stream and this session |
| `geometry` | the contract's `Geometry`: `generation` (starts at 1), `source` (the Android display ID plus 1), `kind` `display`, `width` and `height` equal to the stream's size |
| `capabilities` | the phone's contract capabilities (below) |
| `allowed` | boolean: control may be asked for now (the accessibility service is on) |

`screen.start` stays within its 1,024 bytes.

**Stream messages.** Encrypted on the current session like the other `screen.*` stream messages, outside
the shared `messageId` window. `screen.geometry` and `screen.control` carry the sender's stream `sequence`
(the phone's continues from `screen.start` and its frames, the Mac's from `screen.started`) and are at most
512 bytes. `screen.input` carries the contract's input packet with its own `seq`, at most 2,048 bytes.
Malformed, out-of-sequence or undecryptable messages are dropped and counted, never answered.

| Message | Direction | Fields (besides `version`, `streamId`, `sequence`) | Meaning |
| --- | --- | --- | --- |
| `screen.geometry` | phone to Mac | `geometry` | The display rotated or changed size: a new geometry generation. Frames of the new size start with a key frame carrying its SPS and PPS |
| `screen.control` | either | Mac: `action`: `begin` (with `capabilities`, the Mac's contract capabilities) or `end`. Phone: `state`: `waiting`, `active`, `ended`, `refused` or `available`; with `active`: `session` (1 to 2^53-1) and `input` (the negotiated input capabilities); with `ended` or `refused`: `reason`; with `available`: `allowed` (boolean) | Control during a stream (below) |
| `screen.input` | Mac to phone | the contract input packet | Input for the active control session |

**Capabilities.** The phone sends `screenSource`, `fullDisplaySource`, `h264Encode`,
`captureRequiresPrompt` and `inputHost` with `touch`, `pointer` and `navigation`, plus `keys` and `text` on
Android 13 and later only. The Mac sends `screenViewer`, `h264Decode` and `inputController` with `pointer`,
`touch`, `keys`, `text` and `navigation`. Control uses `Capabilities.negotiated_input` of the two, so on
Android 8 to 12 the Mac offers no typing.

**Control.** While a control-capable stream runs and the phone said control may be asked for (`allowed` in
`screen.start` or a later `available`), the Mac sends `screen.control` `begin`. The phone checks the grant,
the accessibility service, that the screen is unlocked and that the stream is control-capable. With Ask each
time it answers `waiting` and shows its prompt, on the screen (drawn by the accessibility service) and as a
notification, because Android may hide notification content while the screen is shared; it expires after 60 seconds; Don't allow or expiry answers
`refused` `declined`. With Allow without asking, or once the person allows, it begins a contract session
(`HostSession.begin`) bound to this stream, this session and the current geometry, and answers `active`.
Either side ends control without ending the stream: the Mac with `end` (or a contract `stop` packet), the
phone with `ended` and a reason. When the service is turned on or off during a stream, the phone sends
`available` with `allowed`.

| Control `reason` | Meaning |
| --- | --- |
| `user` | the Mac ended control |
| `local_stop` | stopped on the phone (Stop on its indicator or notification) |
| `declined` | the person said no on the phone, or the prompt expired |
| `disabled` | the phone control grant for this Mac is Off |
| `permission` | the accessibility service is off or went away |
| `locked` | the phone is locked |
| `focus` | typing was refused because another display is active, so the phone cannot tell where the text would go |
| `timeout` | 6 seconds without valid input or a heartbeat |
| `rate` | a transition over the rate limit, or more input than the phone can perform in order |
| `invalid` | a sequence gap, an invalid transition, input on an old geometry while something was held, a Control, Alt or Meta key, or a malformed packet |
| `source_changed` | the stream was replaced |
| `failed` | anything else |

An unknown reason reads as `failed`.

`screen.input` follows the rules of `display.input` above with the roles swapped: `session` comes from
`active`, `transport`, `stream` and the first geometry from the `control` object, `geometry` is the
generation the Mac acknowledged, `seq` counts 1, 2, 3, ... within the control session, and `connection` is
the same 16 bytes, `HMAC-SHA256(session key, UTF-8 "bridgey-screen-control-connection-v1" || 0x00 || UTF-8
sessionId)[0..16]`. The first packet is `geometry_ack`; after `screen.geometry` the Mac drops every input it
has not sent yet, forgets its gestures (the phone has already lifted its fingers) and acknowledges the new
generation before sending more. Positions are fractions of the full captured display after the letterbox
is removed. The Mac coalesces motion before assigning `seq`, never drops a numbered transition, keeps within
120 motion, 20 discrete and 10 control packets a second, and sends `heartbeat` every 2 seconds while control
is on. `stop` ends control and is never rate limited.

**What each input does on the phone.** The phone maps a validated position onto its display in its current
rotation by undoing Android's mirroring of the display into the stream. Android fits the display of `W` by `H`
pixels into the stream of `width` by `height`, aspect kept and centred: when `width * H < height * W` the
picture is `cw = width`, `ch = H * width / W` (integers), otherwise `cw = W * height / H`, `ch = height`, at
`left = (width - cw) / 2`, `top = (height - ch) / 2`. The contract's pixel `(px, py)` becomes
`((px + 0.5 - left) * W / cw, (py + 0.5 - top) * H / ch)`, clamped to the display, so a point never lands
outside it. Scroll distances scale by `W / cw` and `H / ch`.

| Input | On the phone |
| --- | --- |
| `touch` (contacts 0 to 9) | One finger per contact: `down` starts a stroke, `move` continues it, `up` lifts it |
| `scroll` | A drag of one extra finger from the packet's position, moving by `dx`, `dy` (stream pixels the content moves, positive right and down, so the finger moves with the content). A new drag goes down alone, then crosses the touch slop in a part of its own, so a list starts dragging before the distance is moved and none of it is lost. It lifts after 150 ms without scrolling, still for the last 50 ms so the list does not fling, and starts again from the same position when it reaches an edge |
| `button` `primary` and `pointer` | A finger while the button is held; `pointer` without a held button does nothing, and `secondary` and `middle` do nothing |
| `navigate` | Android's Back, Home and Recents global actions |
| `text` | Typed into the focused editor through the accessibility input method (Android 13 and later). Dropped when no editor has focus |
| `key` | The named keys and Shift, sent to the focused editor (Android 13 and later). Control, Alt and Meta end control as `invalid` |

Inputs run in packet order. Gestures go out one at a time: Android cancels a gesture in progress when a new
one starts, so each continuation is dispatched only after the previous part completes, from exactly where it
ended, and continues every finger that is still down. Motion that arrives while a part is in flight is
merged into the next part. A part lasts at most 50 ms (far under Android's 60-second limit for one gesture), and at most 64
inputs wait; more ends control as `rate`. Text and keys wait 100 ms after the last finger lifts, so focus can
move to the field that was tapped. Stop on either end, a geometry change, a disconnect, a lock, losing the
accessibility service or a grant change drops every pending input and lifts held fingers where they are
(released keys go up too); a gesture callback that arrives after that is ignored, so a late completion can
never start the next part of a stopped gesture.

**Visible on both ends.** While the Mac controls the phone, the phone shows "MacBook Air is controlling this
phone" with Stop in a small bar drawn over the top of the screen by the accessibility service (so it also
appears in the Mac's picture), and its sharing notification says so too, with Stop control. Stop on the
phone wins over everything queued. The Mac's window says it is controlling, with Back, Home, Recents and
Stop control.

**Security.**

| Threat | Mitigations |
| --- | --- |
| A Mac controls the phone without the person knowing | Unattended access (on by default) lets the person's own Macs control it without a prompt; it can be turned off, and each Mac can be set to Off or Ask each time, which asks on the phone for every control session. Agents and servers never get it. Control needs a share (one the person confirmed in Android's dialog, or an unattended screenshot share for a Mac allowed without asking), the accessibility service the person turned on, and an explicit `begin`. The bar and the notification name the Mac for the whole session, with Stop |
| Control outlives the person's intent | Stop on the phone ends control at once; a lock ends the share; turning the grant to Off or the service off ends control; a reconnect never resumes it |
| A grant outlives its Mac or travels | Grants are a private file outside backup, bound to the pinned key, never synced or sent, removed with the Mac; agents and servers never get one |
| Input lands outside the picture the Mac sees | Control-capable shares capture the whole display; positions are fractions of the acknowledged geometry; a rotation blocks input until the new geometry is acknowledged; typing with another display active ends control |
| Reading the phone | The service never reads window content or accessibility trees and never touches the clipboard; typing goes only into the focused editor. Its screenshots are pixels for an unattended share only, sent like video frames and never kept |
| Replayed, spliced or flooded input | The contract binds session, transport, the connection nonce, stream and geometry; its sequence rejects replays and gaps; rate limits and a bounded queue end control rather than drop a held transition |
| A stuck finger | Every stop, rejection that stops, geometry change and disconnect lifts held fingers where they are; late callbacks are fenced |

### Text messages (`sms_draft1`)

Status: **Draft, edition only.** Bridgey by Round Robin shows the phone's SMS conversations on the
Mac, Pushbullet style: a Messages window with the conversation list, each conversation, new messages
to a contact or number, MMS images (read only), delivery status and the SIM each conversation uses.
A text message notification gets a Reply field on the Mac that works whichever messaging app the
phone uses. Off by default on both sides; upstream peers never see any of it.

**Negotiation.** `features.update` gains `sms_draft1`. The phone sets it while its Text messages
switch is on for that Mac; the Mac sets it while its own Text messages setting is on. `sms.*`
messages and the two `notifications.post` fields below go only to a peer whose latest map shows the
key `true`. A phone that turns the feature off sends the key `false`, and the Mac then deletes what
it kept for that phone.

**Permissions and privacy.** The phone reads the SMS provider (`READ_SMS`), sends with `SmsManager`
(`SEND_SMS`), looks up names (`READ_CONTACTS`) and, on dual-SIM phones, lists SIMs
(`READ_PHONE_STATE`). It asks only when Text messages is turned on, and never becomes the default SMS
app: Android writes messages Bridgey sends into the provider itself. Message bodies, numbers and
names travel only inside the encrypted session and are never logged on either side. The phone keeps
nothing; the Mac keeps a cache (below) and MMS images only in memory.

**Fields on `notifications.post`** (phone to Mac, only to a Mac that shows the key, only for the
default SMS app's notifications):

| Field | Type | Meaning |
| --- | --- | --- |
| `smsReply` | boolean | the phone can answer this notification: the Mac shows one Reply field and sends `sms.send` with `notificationId` |
| `smsThreadId` | integer, optional | the conversation the newest message belongs to, so a click opens it |

The phone answers a notification reply through the messaging app's own reply (RemoteInput) when the
app offers one, so chat features such as RCS keep working, and through `SmsManager` when it does not,
or always when the phone's "Send replies as SMS" switch is on (for apps whose reply is unreliable).
SmsManager replies go to the conversation's single participant from the SIM it last used.

**Messages.** Encrypted like `codes.*` (`messageId` in the replay window), `version: 1`. Requests
carry a `requestId` (UUID) that the answer echoes.

| Message | Direction | Fields | Meaning |
| --- | --- | --- | --- |
| `sms.status` | phone to Mac | `read`, `send`, `contacts` (permissions), `sims` (`subId`, `slot`, `label`), `cursor` | sent after each `features.update` showing the key on both sides and whenever a permission or the SIM list changes |
| `sms.changed` | phone to Mac | `cursor` | the provider changed; at most one every 2 seconds |
| `sms.threads` / `sms.threads_page` | Mac asks, phone answers | `before` (date), `limit` up to 50 / `threads`, `more` | conversation list, newest first |
| `sms.messages` / `sms.messages_page` | Mac asks, phone answers | `threadId`, `before` (`date`, `id`), `limit` up to 100 / `messages`, `more` | one conversation, newest first |
| `sms.sync` / `sms.sync_page` | Mac asks, phone answers | `since` cursor, `limit` up to 200 / `messages`, `cursor`, `more`, `reset` | everything newer than the Mac's cursor |
| `sms.send` / `sms.send_status` | Mac asks, phone answers | `body` and one of `threadId`, `address`, `notificationId`, optional `subId` / `status`, `reason`, `via` | send one SMS; statuses `sending`, `sent`, `delivered`, `failed`, `refused` |
| `sms.attachment` / `sms.attachment_data` | Mac asks, phone answers | `partId` / `mimeType`, `width`, `height`, `data` | one MMS image as a JPEG of at most 28 KiB |
| `sms.contacts` / `sms.contacts_result` | Mac asks, phone answers | `query` / up to 20 `contacts` | names and numbers for a new message |
| `sms.mark_read` / `sms.mark_read_result` | Mac asks, phone answers | up to 50 `threadIds` / `results` (`threadId`, `result`) | conversations read on the Mac: the phone runs the messaging app's own Mark as read on the notifications it still shows for them |
| `sms.blocked_numbers` / `sms.blocked_numbers_result` | Mac asks, phone answers | optional `address` / `result` | opens Android's Blocked numbers screen on the phone |

Pages stay under 40 KiB of plaintext (the frame limit is 64 KiB); the phone stops adding entries
and sets `more`. A message is `{id, threadId, direction, status, date, address, body, truncated?,
subId?, read, parts?}`; ids are `s<_id>` for SMS and `m<_id>` for MMS, so the two provider tables
never collide. Bodies over 4,000 UTF-16 units are cut and marked `truncated`.

**Incremental sync.** The cursor is the newest `_id` of the SMS and MMS tables. A Mac with no cache
takes the cursor from `sms.status` as its starting point (it never copies the whole history) and
loads the newest conversations; older conversations and older messages load only when scrolled to.
After that it sends `sms.sync` on connect and after each `sms.changed`. The phone reads each table in
`_id` order from the cursor, so a page never skips a message, and answers `reset: true` when the
cursor is ahead of the phone (a restored phone) or more than 1,000 messages behind; the Mac then
drops its cache and starts again. Opening a conversation refreshes its newest page, which picks up
delivery reports and messages deleted on the phone.

**The Mac's cache.** At most 200 conversations and the newest 200 messages of each, per phone, in one
file under Application Support with permissions 0600. It is deleted when Text messages is turned off
on the Mac, when the phone turns it off, when the phone is forgotten, and from Reset. No cloud.

**Limits and safety.** `sms.send` goes to one recipient: a conversation with several people is
refused (`group`) and the Mac says to answer it on the phone. Emergency numbers are refused. At most
one send per second and 30 in 10 minutes per Mac (`rate_limited`); Android's own premium-number and
volume prompts still apply on the phone. At most 4 open `sms.attachment` requests per Mac.

**Managing conversations from the Mac.** Pin, mute, archive, read state, Mark as unread and Delete
(a conversation or one message) are this Mac's own: they live in a small per-phone file next to the
cache (0600, no message text), are never sent anywhere, and go when the cache goes (Forget, Text
messages off on either device, Reset). Android lets only the default SMS app write to the SMS
provider, so nothing the Mac does changes the phone's messages; Delete says "Removes it from this
Mac. It stays on your phone." and keeps a tombstone (thread ID, its newest message's date and ID) so
the next sync does not bring it back until a newer message arrives. An archived conversation comes
back when a newer message arrives unless it is muted. A muted conversation shows no banner on the
Mac (the phone sends `smsThreadId` with each SMS notification).

Two things do reach the phone:

- **Mark as read.** When a conversation is read on the Mac (opened, or marked read) and the phone
  still counts it unread, the Mac sends `sms.mark_read`. For each conversation the phone looks at the
  default SMS app's notifications it still shows (matched to conversations as for replies: by text,
  sender and time), and runs the app's own action tagged `SEMANTIC_ACTION_MARK_AS_READ`, which marks
  the messages read in the app and clears the notification. Each conversation's `result` is `marked`,
  `not_shown` (no notification for it, so it stays unread on the phone), `no_action` (the app's
  notification has no Mark as read) or `failed`. The Mac says which, in plain words. A phone that
  does not know the request (older than this draft revision) never answers; the Mac treats that as
  not reaching the phone.
- **Block on phone.** Only the default dialer, the default SMS app and the carrier may add to
  Android's blocked list, but any app may open the system Blocked numbers screen
  (`TelecomManager.createManageBlockedNumbersIntent`). `sms.blocked_numbers` opens it at once when
  Bridgey is in front on the phone (`opened`), otherwise Bridgey posts a notification that opens it
  when tapped (`notified`), because Android does not let an app open a screen from the background;
  `unavailable` when the phone has no such screen (for example a secondary user). The number is
  shown so the person can add it there.

**Codes from messages.** Unchanged: SMS notifications still carry `smsDefaultApp` and the Mac still
reads codes from them. The conversation view offers Copy code on a message that looks like it holds
one, using the same engine and guard as the notifications.

## Draft: folders, places and settings sync

**Draft, edition only until accepted upstream.** Bridgey by Round Robin implements
this first; upstream clients never receive these messages. Implemented: folders
Mac to phone and places on the phone (Files 2.0, first slice), phone to Mac (second
slice, below) and settings sync (v0.10). The full design, user
experience and reasons are in [folders-and-settings-sync.md](folders-and-settings-sync.md).

### Negotiation

Three keys join the encrypted `features.update` map. A missing key is false, and
a client sends the messages below only while the peer's latest map shows the key
true (all three count as false until the first map of a session arrives):

- `folders`: folder transfers; mirrors `files` (no separate switch); Android 10+.
- `places`: the receiver serves `places.*`; mirrors `files`.
- `settings_sync`: settings sync; global and per-device switches, on by default.

Until upstream accepts this draft, the edition advertises `folders_draft1`,
`places_draft1` and `settings_sync_draft1` instead, so a different upstream design
under the final keys can never be confused with this one.

### Common rules

All messages are AES-GCM payloads in the current transport (`kind`, `sessionId`,
unique `messageId`, `nonce`, `ciphertext`), accepted only in the connected session
after the replay check. `folders.offer`, `folders.rejected`, `folders.cancel` and
`folders.cancel.ack` repeat the folder transfer ID in the outer `transferId`; a
receiver with Files off answers an outer-only `folders.rejected` without decrypting
and resends `features.update`. Folder and places payloads carry `version: 1`,
settings payloads `schema: 1`. Plaintext is at most 8 KiB, except
`folders.manifest`, `folders.complete`, `folders.result`, `places.listed` and
`places.children` (32 KiB) and `settings.snapshot`/`settings.update` (16 KiB).
A payload that fails decryption closes the session as today; one that decrypts
but fails validation is answered with an error and leaves the session up. IDs are
lowercase UUIDs and are never reused.

### Places

Places are folders on the receiver that its user granted (on Android, persisted
Storage Access Framework tree grants) plus its default received-files folder
(`placeId` `default`). `places.list` always answers with the receiver's folder
destination mode; places, browsing and folder creation are served only in
`sender_picks`. Senders send `places.list` before every folder.

- `places.list` `{version, requestId}` answers `places.listed` `{version, requestId,
  mode, places[], fixedLabel}`: `mode` is `sender_picks`, `receiver_asks` or
  `fixed`; `places` (empty unless `sender_picks`, at most 17) holds `placeId`
  (`default` or 22-character base64url random ID, never a URI or path), `label`
  (64 characters), `available` (bool), `freeBytes` (integer or null);
  `fixedLabel` is the display path of the default folder in `fixed` mode.
- `places.browse` `{version, requestId, placeId, path, cursor}` answers
  `places.children` `{version, requestId, placeId, path, folders[], fileCount,
  folderCount, nextCursor}`: folder names only, at most 500 per page, hidden
  folders excluded. Never file names, sizes, dates or contents.
- `places.create_folder` `{version, requestId, placeId, path, name}` answers
  `places.folder_created` `{version, requestId, placeId, path, name}`; a repeated
  `requestId` returns the first answer.
- Failures answer `places.error` `{version, requestId, code}`. At most 4 requests
  in flight and 20 per 10 seconds; senders time out after 8 seconds.

### Folder transfer

1. The sender sends `folders.offer` `{version, folderTransferId, rootName,
   fileCount, folderCount, totalSize, pageCount, manifestSha256, destination?,
   resume, skipped?}`, then `pageCount` `folders.manifest` pages `{version,
   folderTransferId, page, entries[]}` in order. `destination` `{placeId, path}`
   is present only when the sender picked it. Entries are `{type: "dir", path}`
   or `{type: "file", path, size, sha256, modified?}` in depth-first pre-order,
   siblings by UTF-8 byte order; each entry's index is its position across pages.
   `manifestSha256` is SHA-256 over `"folder-manifest-v1\n" + rootName + "\n"`
   followed, per entry, by `type \0 path \0 size \0 sha256 \n` (`0` and empty
   for folders). An empty folder has no entries: `pageCount` 0 and no pages
   (edition call; every other offer has 1 to 128 pages). `skipped` counts what the
   sender left out (`links`, `hidden`, `system`, `unreadable`, `tooLarge`,
   `notDownloaded`, `tooLong`, `other`); unknown counters are ignored.
2. Within 15 seconds of the last page the receiver answers `folders.accept`,
   `folders.waiting` `{version, folderTransferId, reason, timeoutSeconds}`
   (`destination` or `conflict`, while its user answers), `folders.conflict` or
   `folders.rejected` `{version, folderTransferId, code, entry?, neededBytes?,
   freeBytes?}`. The receiver's own mode decides; an offer without `destination`
   reaching a receiver in `sender_picks` is handled as `receiver_asks`.
3. When the target exists, the receiver applies its preset choice if it has one.
   If it asks and the sender picked the destination, the receiver
   sends `folders.conflict` `{version, folderTransferId, existing, clashingFiles,
   clashingFolders, newFolderName, choices[], timeoutSeconds}` and the sender
   answers `folders.resolve` `{version, folderTransferId, choice}` with `merge`
   (clashing files kept as `name (1).ext`), `replace` (clashing files replaced
   after verification), `new_folder` (`Name (1)`) or `cancel`. Otherwise the
   receiver asks its own user. A `replace` answered by the sender asks the
   receiver's user again unless that device allows other devices to replace
   files (a local switch, off by default); meanwhile the receiver sends
   `folders.waiting` with reason `conflict`. Questions time out after 180 seconds and cancel;
   nothing is written and nothing is overwritten. A folder is never replaced by a
   file or the reverse; such clashes keep both.
4. `folders.accept` `{version, folderTransferId, rootName, destinationLabel,
   choice, completedBitmap}` gives the final root name and display path.
5. Each file then uses the existing `files.offer`, `files.chunk` and
   `files.complete` messages. The offer adds `folderTransferId`, `entry` (strictly
   increasing since accept) and `path`, which must match the manifest entry
   (`name`, `size` and `sha256` too). Inside a folder transfer the sender does not
   wait for `files.accept` or for a file's last chunk acknowledgement; at most 64
   chunks are unacknowledged across the folder and at most 32 files await
   `files.complete.ack`. Chunks of different files never interleave. A file the
   receiver cannot save is answered `folders.entry_failed` `{version,
   folderTransferId, entry, transferId, code}`, its remaining chunks are dropped,
   and the transfer goes on; 50 failures cancel it. The receiver creates folders
   in manifest order as it reaches them and the remaining empty folders at the end.
   Outside a folder transfer, sender paths are still never accepted.
6. The sender ends with `folders.complete` `{version, folderTransferId, sentFiles,
   failedCount, failed[]}`; the receiver answers `folders.result` `{version,
   folderTransferId, status, savedFiles, savedBytes, createdFolders, renamedFiles,
   replacedFiles, failedCount, failed[]}` with `status` `complete` or `incomplete`
   (`failed` lists at most 500 `{entry, code}`).

Either side may send `folders.cancel` `{version, folderTransferId, reason, code?}`
(`user`, `timeout`, `policy` or `error`), answered by outer-only
`folders.cancel.ack`. Completed files stay; the file in progress is deleted.
One folder transfer is active per direction per session.

**Resume.** Both sides keep a journal per transfer until 24 hours after its last
progress, and the sender resumes by itself whenever the devices reconnect in that
window. After a
reconnect the sender resends the offer with the same `folderTransferId`,
`resume: true` and the manifest; a receiver whose journal matches peer and
`manifestSha256` answers `folders.accept` with its stored choice and
`completedBitmap` (base64, bit `i` set when entry `i` is done, least significant
bit first), else `folders.rejected` `resume_unavailable`. Finished files are not
sent again; an interrupted file restarts from byte 0 under a new transfer ID
(with `files_resume_draft1` at both ends it continues after its verified bytes
instead: see [Resuming files](#resuming-inside-folders)).

**Names and limits.** Every new name (root, path components, created folders) is
a portable name: NFC; U+0000 to U+001F, U+007F and `" * / : < > ? \ |` replaced
by `_`; no leading spaces and no trailing spaces or dots; never empty; Windows
device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9`) get `_`;
names ending `.bridgey-part` get `_`; at most 220 UTF-8 bytes. Senders convert,
receivers reject anything that is not already portable. Siblings may not clash
after NFC and lowercasing. Paths: at most 32 components and 1,024 bytes, no
empty, `.` or `..` components. Per transfer: 10,000 files, 2,000 folders, files up
to 10 GiB (also with `files_large_draft1`), 1 TiB in all, manifest at most 128 pages
of 256 entries and 4 MiB.

**Error codes:** `unsupported`, `unsupported_schema`, `policy`, `busy`,
`invalid_message`, `invalid_manifest`, `limit_exceeded`, `insufficient_space`,
`place_unavailable`, `not_found`, `exists`, `invalid_name`, `timeout`,
`declined`, `io_error`, `verification_failed`, `source_changed`, `unreadable`,
`resume_unavailable`, `too_many_failures`, `cancelled`.

### Settings sync

When both peers report `settings_sync`, each sends `settings.snapshot` `{schema,
maxSchema, records}`; local edits follow as `settings.update` `{schema, records}`.
A record is `{value, changedAt, version, changedBy}` (bool or string value, Unix
ms, counter, device ID or empty). Schema 1 keys: `files.folder_destination`,
`files.folder_conflict` (`ask`, `merge`, `replace`, `new_folder`),
`clipboard.automatic`, `pair.clipboard.automatic` (scoped to the two devices),
`activity.previews`, `display.reduce_motion`. Device names, folders, places,
feature switches and update channels never sync.

A local edit sets `changedAt` to the larger of now and the current `changedAt`
plus one, and increments `version`. The higher `changedAt` wins, then the higher
`version`, then the larger `changedBy`. A winning remote record is stored
unchanged and never re-sent as a new edit, so updates cannot ping-pong. Receivers
answer `settings.ack` `{schema, ackOf, applied[], kept[]}` and send their newer
records for `kept` keys unless already sent to that peer; unknown keys and invalid records are skipped one by
one; an unsupported schema is answered `settings.error` `{schema, code, maxSchema}`
(`unsupported_schema`), and a payload that fails validation `invalid_message`.

A record that arrives with a `changedAt` more than a year ahead of the receiver's clock is not stored or passed on, and is
answered `invalid_message`; the other records in the message still count. When both sides of a first connect are new, the
phone asks; between two computers, the one with the lower device ID.

**Between more than two devices (1.2).** One rule holds for `settings.snapshot` and `settings.update` alike:

- A record goes back to the device it came from, and on to a third device only when all three are the person's own: never to
  or from a server, an agent, a guest or a device paired by an invite.
- `feature.remote_input`, `feature.mac_actions` and `feature.screen` are each device's own. They are never sent, and
  a record for them is skipped.
- Each device stores which device a record arrived from, with the record. It never uses `changedBy` for this: that is
  what the sender wrote.
- A device that was away takes a chosen value over its own chosen one when it wins by the rule above, except a value its person
  declined with Keep mine, or one from before it ran 1.2. A device on 1.1 keeps both until Apply to all.
- Between two devices on one account list the messages carry no records: those settings travel signed, in `account.*`.

Vectors: [`settings-sync-1.2.json`](../protocol/test-vectors/settings-sync-1.2.json). Design:
[section 8.6](folders-and-settings-sync.md#86-between-all-of-a-persons-devices-12).

As built in v0.10 ([section 8.4](folders-and-settings-sync.md#84-as-built-v010-2026-10-27)):
28 keys sync, feature switches included (`feature.<key>`, `clipboard.automatic`,
`clipboard.files`, `focus.share`, `focus.follow`, `codes.enabled`) next to the four preferences and
the two folder switches `files.folder_include_hidden` and `files.folder_include_system`;
per-device grants and overrides, permissions, pairing, paths and the file access guards never
sync. Live updates apply when they win by the rule above. In a snapshot, a setting the receiver never chose
(`version` 0) takes the sender's; two different chosen values follow the 1.2 rule above. Snapshots and updates
may carry `waiting` (keys that are on but wait for a permission on the sender). More than 20
`settings.*` messages from one peer in 10 seconds are dropped and answered `settings.error`
`rate_limited`. Threat model: [section 8.5](folders-and-settings-sync.md#85-threat-model-settings-sync).

## Draft: phone files, media and folders both ways

**Draft, edition only until accepted upstream** (Files 2.0, second slice). It builds
on the folders and places draft above and changes none of its messages; it adds
optional fields and new kinds that a peer sends only after the matching key below.
Design, user experience and performance budgets: [files-browse.md](files-browse.md).

### Negotiation

Two more keys in the encrypted `features.update` map, false when missing and
until the first map of a session arrives:

- `files_browse_draft1`: this device serves the browse requests below
  (`places.list` with `purpose: "browse"`, `places.files`, `media.*`,
  `places.download`) and accepts upload offers (`folders.offer` with `into`).
  On Android it is true when Files is on for the peer, the phone runs Android 10
  or newer, and its local switch "Let other devices browse this phone" is on (on by
  default). Macs advertise it false; they browse but serve nothing.
- `folders_receive_draft1`: this device accepts `folders.offer` from the peer
  (Files on for it). The first slice's Mac advertised `folders_draft1` while it
  only sent folders, so phones look for this key before sending a folder to a Mac.
  Phones advertise both keys; a Mac sending to a phone still checks `folders_draft1`.

Receivers refuse every message below when they did not advertise the key that
covers it (`places.error` `unsupported` for requests, `folders.rejected`
`unsupported` for offers).

### Common rules

The rules of the folders draft apply: AES-GCM payloads in the current transport,
connected session only, replay check, `version: 1`, unknown fields ignored, IDs are
lowercase UUIDs that are never reused, a payload that decrypts but fails
validation is answered and leaves the session up. Plaintext limits: requests
8 KiB; `places.files_page` and `media.page` 32 KiB; `media.thumbnails_batch`,
`media.preview_part` and `media.range_part` 44 KiB (45,056 bytes: after AES-GCM
and base64 the frame stays under 61 KB, inside the 65,536-byte limit). Every
request is answered within 8 seconds (the first part for streamed answers) or
fails on the asking side with `timeout`. Failures answer `places.error`
`{version, requestId, code}`.

Two lanes per session, each with its own budget; going over answers `busy`:

| Lane | Requests | Budget |
| --- | --- | --- |
| Browse | `places.list` (browse), `places.files`, `media.list`, `places.download` | 4 in flight, 40 per 10 s |
| Media (low priority) | `media.thumbnails`, `media.preview`, `media.range` | 4 active, 60 per 10 s |

Media lane answers are low priority: the serving device sends them only while no
file chunk, acknowledgement or control message waits in its send queue, so
thumbnails never slow a transfer. `replaces` (a `requestId` of the same session)
cancels an earlier media request when the new one is accepted; `media.cancel`
`{version, requestId}` cancels one without a new request and is not answered.
Parts already on the wire may still arrive and are dropped by the asker.

**Privacy.** Nothing here returns content URIs or file system paths. Names,
sizes, dates and thumbnails stay inside the encrypted session; neither side logs
them unless its own Privacy › Logging switch for file names allows it.

### References

A `ref` addresses one item on the serving device, in one of two forms:

- `{"placeId", "path", "name"}`: an item in a place. `path` follows the existing-path
  rules (5.3 of the folders design) and `name` is one existing component (1 to 255
  bytes, no `/`, NUL or control characters, never `.` or `..`), resolved by exact
  name. Hidden items (names starting with ".") and part files are never resolved.
- `{"mediaId": "1234"}`: a photo or video from the phone's media library (the
  decimal MediaStore `_ID`, at most 20 digits), only while the phone has photo
  access. Never a URI.

### Places for browsing

`places.list` `{version, requestId, purpose: "browse"}` answers `places.listed`
as before, plus: `places` lists every place whatever the folder destination mode
(`default`, then granted places by label, with `available`), `writable` (bool: the
phone's "Allow other devices to change files here" switch), `media` (`full`,
`partial` or `none`: photo and video access) and `documents` (bool: at least one
place is indexed for recent documents). Without `purpose` the request is unchanged.

### Listing a folder

`places.files` `{version, requestId, placeId, path, cursor, sort, descending}`:
`sort` is `name` (default), `modified`, `size` or `kind`; `cursor` is the opaque
string from the previous page. Answer `places.files_page`
`{version, requestId, placeId, path, entries[], folderCount, fileCount,
nextCursor, writable}`. An entry is `{name, dir, size, modified, mimeType, thumb}`:
`size` is null for folders, `modified` Unix ms or null, `mimeType` null for
folders, `thumb` true when `media.thumbnails` can make a thumbnail (images, videos,
and documents whose provider supports thumbnails). Folders first, then files, each
in sort order (names compare case-insensitively, then exactly). Hidden items and
part files are neither listed nor counted. At most 200 entries per page and
32 KiB. Served in every folder destination mode. Errors: `not_found`,
`place_unavailable`, `policy`.

### Media library and recent documents

`media.list` `{version, requestId, kind, cursor, limit}`: `kind` is `media`
(photos and videos, newest first by date taken, else date added), `files` (recent
documents: files in indexed places that are not images or videos, newest first by
modified) or `recent` (both, newest first). `limit` 1 to 200, default 100.

Answer `media.page` `{version, requestId, kind, items[], nextCursor, access,
indexing}`. An item is `{ref, name, size, modified, mimeType, width, height,
durationMs, thumb, location, taken}`; `width`, `height` and `durationMs` are null when
unknown; `location` is a display path such as "Camera" or "Documents/Invoices" (at
most 128 characters); `taken` (optional, media items only) is the Unix ms the list is
sorted by (date taken, else date added), so the asker's day headers follow the same
order as the items. Older phones leave it out; askers then use `modified`. `access` is the photo access (`full`, `partial`, `none`;
with `none`, `kind: media` returns no items). `indexing` is true while the phone
refreshes its document index; the asker may list again later. The document index
covers granted places only (Android shared storage has no other way to see
documents without broad permission).

Askers cache by device ID, `ref`, `modified` and `size`: the same four always
mean the same bytes.

### Thumbnails

`media.thumbnails` `{version, requestId, items[], size, replaces}`: 1 to 64 items
`{key, ref}`, `key` 1 to 64 characters of `[A-Za-z0-9_-]` chosen by the asker;
`size` is the longest edge in pixels, 64 to 512 (default 256). The phone makes
them in the order asked (the asker puts visible items first) and sends each as soon
as it is ready, so one slow item does not hold back the rest; askers match thumbnails
by `key`. The answer is one or more
`media.thumbnails_batch` `{version, requestId, thumbs[], missing[], done}`. A thumb is
`{key, mimeType, width, height, tint, data}`: `data` is base64 image bytes, at most
24 KiB per thumbnail (WebP from Android 11, JPEG before; quality drops until it
fits), `tint` the average colour as `#rrggbb` for placeholders. `missing` lists
keys without a thumbnail (not found, unsupported type, decoding failed). As many
thumbnails as fit go into each batch; the last batch has `done: true`.

### Previews and ranges

`media.preview` `{version, requestId, ref, size, replaces}`: `size` 512 to 2048
(longest edge). For videos the poster frame. Answer: consecutive
`media.preview_part` `{version, requestId, index, count, mimeType, width, height,
tint, data}`, each with at most 32 KiB of image data; the whole preview is at most
1 MiB (quality drops until it fits). Errors: `not_found`, `unsupported`.

`media.range` `{version, requestId, ref, offset, length, replaces}`: bytes of a
file (not a folder), `length` 1 to 4 MiB. Answer: consecutive
`media.range_part` `{version, requestId, offset, fileSize, modified, data, last}`
from `offset`, each with at most 32 KiB; `last` is true on the final part (end of
the range or of the file). `fileSize` and `modified` describe the whole file so
the asker notices a change. Ranges are previews (a hover prefetch of a video's
first seconds, streamed playback): they carry no hash, so a saved copy always goes
through `places.download`.

### Downloads

`places.download` `{version, requestId, items[]}`: 1 to 100 refs (files and
folders; a folder brings its subtree, hidden and system files skipped and
counted). Answer within 8 seconds `places.download_started` `{version,
requestId, folderTransferId, rootName, fileCount, folderCount, totalSize}`, or
`places.error` (`not_found`, `place_unavailable`, `limit_exceeded`, `busy`,
`policy`). The phone then sends a `folders.offer` with that `folderTransferId`,
`into: true` and `downloadRequestId`, and the transfer runs as any folder
transfer (manifest, verified files, journal, resume). Downloads wait their turn
behind other folders in the same direction, in request order.

### Folder offers: `into`, downloads and uploads

`folders.offer` gains two optional fields:

- `into` (bool, default false): the entries land directly in the destination
  folder; no root folder is created. `rootName` is still a portable name, used for
  display and the digest only (the first top-level item's name). A top-level entry
  whose name clashes with an existing item (compared without case) is saved as a
  copy, "Name (1)" or "name (1).ext"; nothing is merged, replaced or asked.
  `folders.accept` answers `choice: none`.
- `downloadRequestId` (UUID): the offer answers a `places.download` of the
  receiver. The receiver lands it where that request said, without asking. From a
  phone to a Mac, `into` is valid only with a pending (or journaled) download
  request; anything else is rejected `policy`. A resumed download repeats it.

Uploads (Mac to phone, from a browser): `into: true` with `destination` required.
The phone rejects them with `read_only` while "Allow other devices to change files
here" is off, and `policy` while browsing is off. Ordinary folders sent from the
Mac's send sheet are unchanged (the phone's folder destination mode governs them).

Folders from the phone to the Mac (no `into`): phones send no `destination` (a Mac
serves no places). The Mac's own setting decides: "Always save to Received files"
(`fixed`, the default) or "Ask on this Mac each time" (`receiver_asks`, a Save
panel). "When a folder already exists" works as on the phone; the Mac asks its own
user and answers `folders.waiting` meanwhile. Same timeouts, journal and resume.

An offer the receiver never accepted (the connection dropped before
`folders.accept`) may be offered again after the reconnect with the same
`folderTransferId` and `resume: false`; the receiver treats it as new, since
nothing was written. Accepted offers resume as in the folders draft.

New error code: `read_only` (writing into the phone's places needs its "Allow
other devices to change files here" switch).

### Free space

Every `places.listed` reply, with or without `purpose` and in every destination
mode, carries `defaultFreeBytes` (integer or null): free bytes where a file or
folder sent now would land by default. `folders.accept` carries `freeBytes`
(integer or null) for the chosen destination. Senders compare these with what a
send writes and block it when it would not fit with the receiver's 64 MiB margin,
or warn when less than 1 GiB would remain. Values are best effort; the receiver
still checks and answers `insufficient_space`.

## Draft: Connect anywhere (`connect_draft1`)

Status: **draft, edition-only, phase 1 built** (Bridgey by Round Robin). Design, numbers and the
phases: [connect-anywhere.md](connect-anywhere.md). Every wire string is unbranded so the protocol can
be offered upstream. Peers that do not both advertise the key keep today's transport unchanged.

### Negotiation

`features.update` gains the draft key `connect_draft1`. A device sets it for every peer while
"Connect away from home" is on and its Connect anywhere core loaded. It is read like every draft key:
`true` only for JSON `true`. (The spec's `capabilities` array is replaced by this key, following the
contract's rule for drafts.)

### The tunnel

New routes (a learned LAN or private-network address, ICE through the control service, a relay)
carry QUIC, never plain TCP:

- UDP, port 42458 when free. ALPN `bridgey/1`, TLS 1.3 only, a self-signed Ed25519 certificate on
  both sides (new at each start and every 24 hours). When signalling supplied the peer's `certSha256`
  (SHA-256 of the DER, base64url), the certificate must match it; a direct dial to a learned address
  has no pin and relies on the signatures below.
- STUN, TURN and QUIC share one socket, told apart by the first byte (RFC 9443), so QUIC does not
  grease the fixed bit.
- Stream 0, the first client-initiated bidirectional stream, carries the newline JSON session of this
  document unchanged, with its 65,536-byte frame limit. The core copies the stream's bytes without
  looking at them, so binary frames of fast transfers (`files_fast_draft1`, up to about 1 MiB each)
  travel inside it too; the limit is for JSON frames. The QUIC client sends `pairing.offer`.
- **Channel binding.** On a tunnel, `pairing.confirm` signs this transcript instead of
  `bridgey-auth-v1` (NUL-separated, initiator = the side that sent `pairing.offer`):

  ```text
  "bridgey-auth-v2" \0 sessionId \0 initiatorDeviceId \0 responderDeviceId
    \0 initiatorEphemeralKey \0 responderEphemeralKey \0 base64(exporter)
  exporter = TLS-Exporter("EXPORTER-bridgey-tunnel-v1", "", 32)
  ```

  A relay or a man in the middle that terminates QUIC on both sides sees two different exporters,
  so the signatures fail. `bridgey-auth-v1` stays the transcript on TCP.
- Tunnels carry trusted devices only, as a plain protocol 2 reconnect: an offer from a device that
  is not already paired, a committed offer (a new pairing), or an offer or answer without
  `protocolVersion` 2 closes the tunnel without a prompt. Both ends refuse to confirm a tunnel session
  without envelope tags, so every frame inside carries `tag` and goes through the replay window; a
  tunnel can never fall back to protocol 1. Pairing stays on the local network, where the code is
  compared (remote pairing by invite is a later phase).
- Duplicates follow the existing rule: both sides keep the session dialled by the lower device ID,
  the newer one if that side dialled both. The QUIC client of an ICE tunnel is always the lower
  device ID.

### LAN first (`lan_first_draft1`)

Status: **draft, edition-only** (24 November 2026). A session on the local network replaces a tunnel
or VPN session for the same device, and no switch cancels a transfer. Builds that have it advertise
`lan_first_draft1` (a capability, always `true`, also to agent devices) in every `features.update`;
decoders read it outside the golden vectors' draft list. Peers without it see no change.

Each session has a tier that both ends work out alike:

| Tier | Session |
| --- | --- |
| 2 `lan` | A socket session (not a tunnel) whose remote address is private: IPv4 10/8, 172.16/12, 192.168/16, 169.254/16; IPv6 fe80::/10 and fc00::/7 except Tailscale's fd7a:115c:a1e0::/48; loopback. IPv4-mapped IPv6 counts as its IPv4. |
| 1 `socket` | Any other socket session: Tailscale (100.64.0.0/10, fd7a:115c:a1e0::/48), other VPNs, public addresses. |
| 0 `tunnel` | A session on a Connect anywhere tunnel, whatever its route label (the two ends can label one tunnel differently). |

When a session authenticates for a device that already has one, in this order:

1. The live session is stale (silent 15 s, 40 s on a tunnel): the new one wins.
2. The live session's peer did not advertise `lan_first_draft1` and is not remembered (below): the rule above (lower dialler).
3. The live session has an active transfer: the new one closes quietly, whatever its tier.
4. The higher tier wins; equal tiers fall back to the lower dialler.

Each end gets the other's `features.update` at its own moment, so in the first moments of a session the
two ends can disagree on step 2. On 24 November, right after a Mac restarted, a tunnel replaced its new LAN
session this way. So builds also send `lan_first_draft2` (always `true`, wherever they send
`lan_first_draft1`) and remember, per trusted device, whether its latest `features.update` carried both keys.
A remembered device goes past step 2 as soon as a session authenticates. Forget and resetting trusted
devices clear the memory. Only builds that remember are remembered, so both ends of a pair start
remembering each other from the same exchange. A 1.0 Beta 2 to 4 peer never sends the second key and sees
no change. Remembering `lan_first_draft1` alone would split such a pair: the newer end would rank tiers
while the older one still used the lower dialler, and both sessions would close. The two memories can
differ only around a change, such as the first session after one end updates or goes back a version.

An active transfer is, with that peer: a file transfer offered and not finished, a folder being sent or
received (Phone files downloads included), a clipboard push or paste fetch, or a speed test. Files and
folders still in a queue do not count, since the peer has not heard of them.

A device connected below tier 2 whose peer advertised the key keeps trying its LAN address: one it is
seen at by Bonjour or NSD on this network now, or a `lan` address from its `connect.addresses` on one of
this device's current subnets. The dial is an ordinary reconnect (same handshake and checks, no prompt).
At most one such dial is in flight per device; one goes at once when the session comes up, discovery or
the network changes or a transfer ends, then every 30 s, and after 3 failures on one network every
5 minutes until the network changes. None goes while a transfer runs. `connect.addresses` never lists a
virtual interface's address (bridges, vmnet, utun, docker, OrbStack's 192.168.139.0/24 and
192.168.215.0/24). Diagnostics log each dial as `transport` / `lan_upgrade` with outcome `dial`, `won`,
`failed` or `skipped_transfer`; `duplicate_replaced` and `duplicate_closed` carry detail `tier` or
`transfer` when this rule decided.

### In-session messages

Encrypted payloads in the current session format (`kind`, `sessionId`, `messageId`, `nonce`,
`ciphertext`), sent only when both peers advertise `connect_draft1`. A malformed payload is dropped
and the session stays.

| Message | Payload |
| --- | --- |
| `connect.setup` | `version` 1, `contribution` (base64 of 32 random bytes), optional `rotate` (boolean). A side that receives a contribution first answers with its own. Both then hold `pairSecret = HKDF-SHA256(cLow ‖ cHigh, salt "bridgey-pair-secret-v1", info idLow \0 idHigh, 32)`, where `cLow` is the lower device ID's contribution, and send `connect.setup.ack` `{version}`. |
| `connect.addresses` | `version` 1, `port` (the sender's UDP port), `addrs` (at most 16 `{a, kind, vpn?}`; `kind` is `lan`, `vpn` or `public6`, `vpn` is `tailscale` or `other`), optional `pairCheck` = base64url(HMAC-SHA256(pairSecret, "bridgey-pair-check-v1")[0..8]). Sent after every `features.update` that shows the key on both sides and when addresses change. Entries with an unknown kind or an unusable address are skipped. When the two pair checks differ (or one side has none), the lower device ID starts `connect.setup`. |

`connect.offer`, `connect.answer`, `connect.candidates`, `connect.restart`, `connect.bye` (in-band
ICE) and `connect.route` are specified in connect-anywhere.md and listed as `designed`: phase 1
signals ICE through the control service only.

### Rendezvous (Bridgey Rendezvous v1)

The edition's control service is `wss://connect.roundrobin.in/v1/ws` (`CONNECT_CONTROL_URL` in
`rr-edition.properties`); anyone can run one (`server/`). WebSocket text frames, one JSON object of at
most 16 KiB, the type in `t`:

| Message | Fields |
| --- | --- |
| `hello` | `v` 1, `node` (P-256 SEC1 public key, base64url), `app`, `keepalive` (60 to 270 s); optional `caps` (`["relay.cloudflare"]`: the client can use Cloudflare relay grants) |
| `challenge` | `nonce` (base64url, 32 bytes), `pow` (leading zero bits, 0 = off) |
| `auth` | `sig`: DER ECDSA-P256-SHA256 over `"bridgey-rdv-auth-v1\0" ‖ nonce ‖ node`, base64url; `pow` when asked: a solution with `SHA-256("bridgey-pow-v1" ‖ nonce ‖ node ‖ solution)` starting with that many zero bits |
| `welcome` | `nodeId` (base64url of SHA-256(node)[0..16]), `now`, `limits`; optional `relays` (`[{id, stun}]`: the pool and each relay's STUN `host:port`) |
| `register` / `registered` | `ids`: the rendezvous IDs (at most 64, replaces the set) / `online`: those whose other side is connected |
| `presence` | `rdv`, `online` |
| `signal` | `rdv`, `side` (0 for the lower device ID), `sid` (base64url, 16 bytes), `body` (sealed, at most 6 KiB) |
| `undeliverable` | `rdv`, `sid` |
| `relay.request` / `relay.claim` | `rdv`, `sid`, `side` (`rtts`, `need`, `estBytes`, `exclude` optional on the request). The claim gets the same relay, with its own credentials. |
| `relay.grant` | `sid`, `relay`: `id`, `kind` (`coturn`, or `cloudflare` only for clients that sent `relay.cloudflare`: no `spki`, Web PKI on `turns:`, paced by the client at `maxKbps`), `urls`, `username`, `credential`, optional `spki`, `expiresAt`, `maxKbps` |
| `relay.warm` | Optional `rtts`, `exclude`, `reclaim` (`{relay, username}`). The node's own relay credentials come back as `relay.grant` with `sid` `"warm"`; a `reclaim` of this node's earlier warm username also returns its credential as `relay.grant` with `sid` `"reclaim"` |
| `relay.denied`, `error` | `code`, `retryAfterMs` |

**Single-flight sign-in.** A client may put hello, sign-in, registration and its warm relay request into the
upgrade request: header `x-bridgey-hello` = base64url(JSON `{v, node, app, keepalive, ts, cnonce, sig, ids?,
warm?, caps?}`), `sig` over `"bridgey-rdv-auth-v2\0" ‖ host ‖ "\0" ‖ ts (8 bytes, big-endian Unix ms) ‖ cnonce (16 bytes)
‖ node`, where `host` is the request's authority (the service compares it with its configured host and takes no
single-flight sign-in without one). The service
takes it within two minutes of `ts` and once per (node, cnonce); then it answers the upgrade with
`x-bridgey-welcome: 1`, sends `welcome` first, and handles `ids` and `warm` as `register` and `relay.warm`.
Without that header in the answer the client signs in with `hello`, `challenge` and `auth` on the same socket.

Derivations and sealing:

```text
rdvId(d) = base64url(HMAC-SHA256(pairSecret, "bridgey-rdv-v1" ‖ d)[0..16]), d = UTC "YYYY-MM-DD"
sigKey   = HKDF-SHA256(pairSecret, salt "", info "bridgey-signal-v1", 32)
body     = base64url(0x01 ‖ nonce(12) ‖ AES-256-GCM(sigKey, nonce, plaintext,
                     aad = "bridgey-signal-v1" \0 rdvId \0 side \0 sid))      side as "0" or "1"
```

Devices register today's and yesterday's IDs, and tomorrow's from 23:00 UTC. The sealed plaintext is
JSON with `t` `offer`, `answer`, `cand`, `restart` or `bye`; offers and answers carry `sid`, `v`,
`ufrag` (8 characters), `pwd` (24), `cands` (at most 24 of `{k, a, p, net?, pri, relay?}`), `cert`,
`ts` and `seq`. Receivers drop bodies more than 5 minutes off or with a `seq` not above the last
one for that session. Relay credentials are TURN REST style:
`username = "<expiry>:<sid prefix 8>.<side>"`, `credential = base64(HMAC-SHA1(secret, username))`,
valid 2 hours. A node's warm relay username is `"<expiry>:w.<tag>"`, tag = base64url(HMAC-SHA256(secret,
"bridgey-warm-v1" \0 nodeId \0 expiry)[0..9]), with the same credential rule, valid 12 hours. Vectors for all of
this: `protocol/test-vectors/connect-v1.json` (`nodeAuthV2`, `turnWarm`).

## Draft: agent devices (`agent_draft1`)

Status: **draft, edition-only** (Bridgey by Round Robin, 2026-11-03). The command is specified in
[agent-cli.md](agent-cli.md); this section is its wire contract. Peers that do not advertise the keys
below never see any of it.

An **agent device** is a headless Bridgey node (today the `bridgey` command, `platform` `cli`) that
pairs with the phone like any device, has its own identity, and gets nothing until the phone's owner grants it.
Grants are decided, stored and enforced on the phone. The agent only learns what it was granted, so it
can give clear errors.

### Remote pairing by invite

The section 6.6 design of [connect-anywhere.md](connect-anywhere.md#66-remote-pairing-qr-code-or-link),
built for agents. Pairing still needs a person at both ends: the code is compared and confirmed on the
phone and in the terminal.

1. **Invite.** The inviter (`bridgey pair`) makes 32 random bytes `secret` and shows
   `bridgey://pair#<base64url(JSON)>`, as text and as a QR code. The JSON is
   `{"v":1,"s":"<base64url secret>","c":"<control URL>","n":"<inviter name>","p":"cli","x":<expiry, Unix seconds>}`:
   `n` at most 64 characters, `p` the inviter's platform, `x` at most 10 minutes ahead. The invite sits
   in the URL fragment, so a link never reaches a web server. A phone refuses an invite that is expired,
   malformed, for another control URL than its own, or longer than 1,024 bytes.
2. **Rendezvous.** Both sides give the Connect anywhere core an invite peer (`invite: true` in its peer
   list, label `invite:<rdv>`), which registers the one rendezvous ID
   `rdv = base64url(HMAC-SHA256(secret, "bridgey-invite-rdv-v1")[0..16])` (no date) and seals
   signalling with `HKDF-SHA256(secret, salt "", info "bridgey-invite-signal-v1", 32)`. The joiner (the
   phone that opened the invite) is side 0, so it is the QUIC client of the tunnel and sends
   `pairing.offer`; the inviter is side 1.
3. **Pairing inside the tunnel.** A plain protocol 2 first pairing (commitment, `pairing.reveal`, the
   `bridgey-sas-v2` code, `pairing.confirm`, envelope tags) with two differences:
   - an invite tunnel carries exactly one committed offer from a device the inviter does not trust yet,
     and is armed for that offer only (Allow pairing plays no part). Any other offer, a second offer, or
     an offer without protocol 2 closes the tunnel;
   - the signed transcript appends the invite: `bridgey-auth-v2` transcript, then `\0` and
     `base64(SHA-256(secret))` (standard base64). A tunnel made from someone else's invite therefore
     cannot complete.
4. **After pairing.** Each side drops the invite peer. The agent then runs `connect.setup` (it starts
   it as the lower device ID or answers it; the existing `connect.addresses` rule), so the pair has its
   own pair secret and reconnects as an ordinary paired device. The invite is single use: the inviter
   forgets it after the first pairing, the expiry, or Ctrl-C.

The phone stores the new device with platform `cli`, always (never from the invite's `p`, which only ever is `cli` in
this version), and every grant off. The phone and `bridgey` refuse a `v: 1` invite whose `p` is not `cli`.

### Invites for every device

Status: **Draft, edition only** (`v: 2`). A phone, a Mac, a Windows or Linux computer and the `bridgey` command make and
accept them. The links are made and read by one implementation, `rust/proto/src/invite.rs`; the vectors are in
`protocol/test-vectors/invite-v2.json`. Everything not said here is as for a `v: 1` invite above.

1. **The link.** `bridgey://pair#<fragment>`, the fragment being base64url without padding of
   `{"v":2,"s":"<base64url secret, 32 bytes>","c":"<control URL>","n":"<name>","p":"<kind>","x":<expiry, Unix seconds>}`.
   `p` is one of `android`, `macos`, `windows`, `linux`, `cli`. Refused: a key given twice, missing or unknown, another
   `p`, another control URL than the reader's own, a link over 1,024 bytes, an expiry past or more than 11 minutes ahead.
2. **Its own keys.** `rdv = base64url(HMAC-SHA256(secret, "bridgey-invite-rdv-v2")[0..16])`, and signalling is sealed with
   `HKDF-SHA256(secret, salt "", info "bridgey-invite-signal-v2", 32)`. The core's peer has `invite: true`,
   `inviteVersion: 2` and the label `invite2:<rdv>`. Neither version falls back to the other.
3. **The pairing.** The joiner is side 0 and commits. `pairing.offer`, `pairing.answer` and `pairing.confirm` carry one
   more envelope field, `platform`: the sender's kind of device, from the same list. The joiner ends the pairing
   unless the answer's kind is the link's `p`. Each end shows the other's name and kind with the six digits.
4. **What is signed.** Each `pairing.confirm` signs the tunnel's `bridgey-auth-v2` transcript, then `\0` and
   `base64(SHA-256(fragment))`, `\0` and the joiner's kind, `\0` and the inviter's kind. The fragment is hashed exactly as
   made or received, so a link changed anywhere on the way cannot pair. The confirm's `platform` must be the one the
   same device showed before the code.
5. **One use.** The tunnel carries one committed offer from a device not paired yet. An offer from a paired device, a second
   offer or a reconnect ends it. Once a code has shown, the invite is used whatever the answer. The Windows and Linux app
   and `bridgey` allow up to five tunnels, or the invite's time, before a code shows; the phone and the Mac allow one. Cancel
   ends the invite at once.
6. **After pairing.** Each end stores the kind the other signed and, apart from it, that it was paired by an invite
   (`pairedBy`). Everything is off for it: on the phone and the Mac it is treated as a server with nothing granted, on Windows and
   Linux every switch for it reads off. The person turns on the usual features or chooses them one by one. A `cli` device
   stays a server, with what a server can get on that device today. The fact stays until the device is forgotten, also when
   it pairs again on the local network; on Windows and Linux it then starts with everything off again.

Builds before this refuse the link, since they check `v == 1`.

### Negotiation

`features.update` gains these draft keys, read like every draft key (`true` only for JSON `true`):

| Key | Who sets it | Means |
| --- | --- | --- |
| `agent_draft1` | the agent, always; the phone, to each agent device | the device speaks `agent.*` |
| `notify_draft1` | the agent (it can send); the phone, while Notify is granted | `notify.post` |
| `ask_draft1` | the agent; the phone, while Ask is granted | `ask.*` |
| `clipboard_request_draft1` | the agent; the phone, while Clipboard request is granted | `clipboard.request` |
| `agent_codes_draft1` | the agent; the phone, while Codes is granted | `codes.query` |
| `agents_mirror_draft1` | the phone and the Mac, to each other, whenever both support it | `agents.*`, `codes.found`, `codes.read` |
| `codes_detect_draft1` | the agent, while it has the code model runner and a model; the phone, while Detect codes is granted | `codes.candidate`, `codes.detected` ([Detect codes](#detect-codes-codes_detect_draft1)) |

An agent's own map lists what it can do. The phone's map to an agent lists what the phone's owner granted: the
original keys `clipboard` (Set your clipboard), `files`, `battery`, `find_device` (which also covers
`ping`) and `notifications` (always `false` for ordinary broadcasts), plus the draft keys above. The phone never
pushes its own clipboard, notifications, text messages or settings to an agent device, whatever
the maps say. Agents receive only answers to their requests, `battery.update` while Battery is granted,
`agent.*` messages, and single files the person sends them with `files.v1` (never on its own, never a folder, and
only to an agent that shows `files_large_draft1`, which every agent that saves files does). Other paired devices (a Mac or another server over the tailnet, Windows) may send an agent
files with `files.v1`; the `bridgey` command saves them in its inbox ([agent-cli.md](agent-cli.md#files-2026-11-27)).

### Notification snapshots (`agent_notifications_draft1`)

`agent.notifications.query` requests the phone's current eligible notifications, newest first, with
`version: 1`, a UUID `queryId` and optional integer `limit` (1 to 20, default 20).
`agent.notifications.result` correlates that ID and returns `status` (`ok` or `unavailable`),
`notifications` and `truncated`. Each item has an opaque `id`, `packageName`, `applicationName`,
`title`, `text` and `postedAt`. The full plaintext is capped at 24 KiB. Unavailable access returns no
content. This command does not dismiss, reply, trigger intents or store a private history.

The phone advertises the dedicated key according to this server's Read your notifications grant.
The generic `notifications` key stays false. The phone checks the grant and authenticated session
again when it queues a response. Revocation or expiry prevents a subsequent content response.
Phone audit records contain only the outcome and count, never titles or bodies. An explicit read
can include sensitive message text visible to Bridgey, so it is independent of Send you notifications
and starts off for every server.

### Grants

| Grant (`bridgey grants`) | Wire key | Shown as | Lets the agent |
| --- | --- | --- | --- |
| `files` | `files` | Send you files | send files to `Download/Bridgey/<device name>` |
| `clipboard` | `clipboard` | Set your clipboard | `clipboard.update`, `clipboard.rich` |
| `clipboard_request` | `clipboard_request_draft1` | Ask for your clipboard | `clipboard.request`; every request needs a tap |
| `notify` | `notify_draft1` | Send you notifications | `notify.post` in the "Agent messages" channel |
| `ask` | `ask_draft1` | Ask you questions | `ask.*` in the "Agent questions" channel |
| `ring` | `find_device` | Ring your phone | `find.start`, `find.stop`, `ping.request` |
| `battery` | `battery` | See battery | receive `battery.update` |
| `codes` | `agent_codes_draft1` | Read codes | `codes.query`: one-time codes your Macs (or an agent with Detect codes) found in your messages and mail |
| `codes_detect` | `codes_detect_draft1` | Detect codes | receive `codes.candidate`: your code text messages when no Mac reads codes |
| `notifications` | `agent_notifications_draft1` | Read your notifications | query a bounded active snapshot; no actions or notification subscription |

Each grant has a **window**: `1h` (for 1 hour), `today` (until midnight on the phone), `7d` (7 days)
or `forever` (until you turn it off). When a window ends the phone turns the grant off, records it, and
sends `features.update` and `agent.grants`. Presets on the pairing screen: "Messages and questions"
(notify and ask), "Files" (files) and "Find my phone" (ring and battery). Codes is never in a preset.

### Messages between an agent and the phone

All are encrypted on the authenticated session like `quick.request` (outer `kind`, `sessionId`, a
unique `messageId` in the replay window, `nonce`, `ciphertext`). Plaintexts are UTF-8 JSON with
`version: 1`; IDs are UUIDs; times are Unix milliseconds. A malformed or undecryptable payload is
dropped and the session stays. Agent text (titles, bodies, labels, `from`) is shown as plain text,
never as HTML or links, with control and bidi characters removed.

| Message | Direction | Payload (besides `version`) |
| --- | --- | --- |
| `agent.hello` | agent to phone | `platform` (`cli`), `app` (at most 64 characters, for example `bridgey 0.1.0`), `os` (at most 64, for example `linux x86_64`). Once per session, after `features.update` |
| `agent.grants` | phone to agent | `grants`: one object per grant: `key`, `state` (`on`, `off` or `waiting`), optional `window`, `grantedAt`, `expiresAt`, `scope` (Files: the folder). Sent after `features.update` and on every change. At most 8 KiB |
| `agent.grant_request` | agent to phone | `requestId`, `keys` (1 to 10 grant names), optional `note` (at most 120). The phone posts "<device> asks for: <grants>" that opens the device's permissions, and marks those grants `waiting` for 24 hours or until the phone's owner decides. 3 an hour |
| `agent.request_result` | phone to agent | `ref` (the request's `messageId`), `requestKind`, `status` `ok` or one of the codes below, optional `retryAfterMs`, `grant`. The answer to `agent.grant_request`, and the refusal of any agent request (`notify.post`, `ask.request`, `clipboard.update`, `clipboard.rich`, `clipboard.request`, `find.start`, `ping.request`, `files.offer`, `codes.query`) |
| `notify.post` | agent to phone | `notifyId`, `title` (1 to 120), optional `body` (at most 1,000), `priority` (`normal` or `high`), optional `tag` (at most 64: replaces this device's earlier notification with that tag), optional `from` (at most 64, shown as "says it is from") |
| `notify.result` | phone to agent | `notifyId`, `status` `posted` |
| `ask.request` | agent to phone | `askId`, `title` (1 to 120), optional `body` (at most 1,000), `options` (0 to 3 of `{id, label}`, `id` matching `[a-z0-9_-]{1,32}`, `label` 1 to 20 characters), `allowText` (then at most 2 options), optional `textHint` (at most 40), `requireUnlock`, `expiresAt` (at most 24 hours ahead), optional `from`. At least one option or `allowText` |
| `ask.posted` | phone to agent | `askId` |
| `ask.answer` | phone to agent | `askId`, `option` or `text` (at most 1,000), `answeredAt` |
| `ask.dismissed`, `ask.expired`, `ask.cancelled` | phone to agent | `askId` |
| `ask.cancel` | agent to phone | `askId`: remove the question |
| `ask.status` | agent to phone | `askId`: the phone repeats the ask's latest message (`ask.posted` while open), or `agent.request_result` with `unknown` |
| `clipboard.request` | agent to phone | `requestId`, `expiresAt` (at most 10 minutes ahead). The phone asks "<device> wants your clipboard" with Send and Deny; Android lets an app read the clipboard only in the foreground, so Send opens Bridgey for a moment |
| `clipboard.response` | phone to agent | `requestId`, `status` (`sent`, `declined` or `expired`), with `sent` `text` and optional `html` (together at most 32 KiB) |
| `codes.query` | agent to phone | `queryId`, optional `service` (at most 64, matched case-insensitively against the service name), `sinceMs` (how far back, at most 3,600,000), optional `newerThan` (a time: only codes posted after it), `waitMs` (0 to 600,000: with no matching code, the phone holds the query until one arrives or the wait ends), `latestOnly` |
| `codes.result` | phone to agent | `queryId`, `codes` (newest first; at most 20), `readers` (how many Macs are reading codes for this phone right now), `timedOut` (the wait ended with no code) |
| `codes.cancel` | agent to phone | `queryId`: drop a held query |

Existing messages keep their meaning for agents: `clipboard.update` and `clipboard.rich` (answered by
`clipboard.ack`), `find.start` and `find.stop` (answered by `find.started` and `find.stopped`; the phone
stops an agent's ring after 60 seconds by itself), `ping.request` (answered by `ping.ack`),
`battery.update`, and `files.offer` and the rest of `files.v1` for Send you files.

**Refusal codes** in `agent.request_result`: `not_granted` (with `grant`), `rate_limited` (with
`retryAfterMs`), `invalid` (over a limit or malformed fields), `busy` (too many pending: 3 asks or 1
clipboard request per agent, 10 asks on the phone, 2 held code queries per agent), `unknown` (no such
ask) and `unsupported`.

**Asks.** A question is a high-importance notification in "Agent questions" with one action per option
and, with `allowText`, a Reply action with inline text. With `requireUnlock` the actions need the device
unlocked (Android 12 and later; before that the tap opens Bridgey). The answer is kept for 24 hours
and sent again at the start of every session until the ask ends, so an agent that was offline gets
it; the agent ignores an `askId` it has already settled. A repeated `ask.request` with a known `askId`
is answered with the ask's current state and never posts twice.

**Codes.** A code is `{"code", "service", "source": "sms" | "email", "app", "postedAt", "latest", "replaced", "via"}`:
`service` as the Mac shows it ("HDFC Bank"), `app` the mail app for email (`gmail`, `outlook`,
`proton`, `spark`) or `messages`, `postedAt` the phone's post time, `latest` for the newest code of its
service, `replaced` for older ones of a service that has a newer code, and `via` every way the same
code came (for example `["sms", "email:gmail"]`). The phone answers from what its Macs sent it (below);
it finds no codes itself.

### Messages between the phone and the Mac (`agents_mirror_draft1`)

The Mac finds codes; the phone grants and logs; agents ask the phone. Encrypted like the messages
above.

| Message | Direction | Payload (besides `version`) |
| --- | --- | --- |
| `codes.found` | Mac to phone | `foundId`, `code` (4 to 12 characters), `service` (at most 64), `serviceKey` (the Mac's normalised service, 1 to 64; for a sender with no known service, the sender lowercased), `source` (`sms` or `email`), `app`, `notificationId` (the phone's, at most 512), `postedAt`. Sent for every code the Mac shows from that phone's notifications, only while the phone's latest `agents.state` lists an agent with Codes on. At most 1 KiB |
| `codes.read` | phone to Mac | `deviceId` and `deviceName` (the agent), `service`, `source`, `app`, `at` (the same time as the phone's own audit entry for that read), `count`. Never the code. The Mac adds it to that agent's activity |
| `agents.state` | phone to Mac | `agents`: one object per agent device: `deviceId`, `name`, `platform`, `app`, `os`, `pairedAt`, optional `lastSeenAt`, `online`, optional `route`, `grants` (as in `agent.grants`), `activity` (the newest 50 audit entries). Sent after `features.update` with the key on both sides and on every change, at most once a second. At most 44 KiB (45,056 bytes), so the encrypted frame stays under 65,536 |
| `agents.grant_set` | Mac to phone | `requestId`, `deviceId`, `key`, `on`, `window` (with `on`). The phone applies it as if the owner switched it on the phone, records it as "changed on <Mac name>", and sends `agents.state` |

The phone keeps codes from `codes.found` in memory only, for 15 minutes, at most 50, folded by
`serviceKey` and code (a second Mac, or SMS and mail, adds to `via`). Codes are never written to disk or
logs on any side.

**Clarifications (Android, 2026-11-03).**

- A `body` keeps its line breaks; every other control and bidi character is removed from agent text. Limits count
  characters (Unicode code points) of the text as sent.
- Anything an agent may not send (a kind outside the agent kinds and the existing kinds its grants cover) is dropped
  and, when it has a `messageId`, answered with `agent.request_result` `unsupported`.
- `ask.cancel` for an ask that already ended repeats how it ended (`ask.answer`, `ask.dismissed` or `ask.expired`)
  instead of `ask.cancelled`, so a late cancel never loses an answer.
- An invite whose `p` is not `cli` is refused in this version. The expiry may be up to 10 minutes and 60 seconds
  ahead of the phone's clock (clock skew).
- The golden `features.update` vectors (protocol-v1.json, `drafts_none`) list the six agent keys too.

### Detect codes (`codes_detect_draft1`)

Status: **draft, edition-only, phase 1** (2026-11-04). Design, the rule and the threat model:
[mesh-and-codes.md](mesh-and-codes.md). An agent with the code model (the `bridgey-codes` crate, the same model,
prompt and guard as the Mac) reads code text messages for the phone when no Mac does.

| Message | Direction | Payload (besides `version`) |
| --- | --- | --- |
| `codes.candidate` | phone to agent | `candidateId`, `source` (`sms`; `email` is designed, not sent), `app` (`messages`), `sender` (at most 64 characters: the notification title, else the app's name), `text` (1 to 600 UTF-16 units: the text with digit boxes joined, which passed the gate), `postedAt`. At most 4 KiB |
| `codes.detected` | agent to phone | `candidateId`, `outcome` (`found`, `none` or `failed`), `code` (4 to 12 letters or digits, with `found` only), `reason` (at most 32, with `failed` only: `model_missing`, `not_configured`, `timeout`, `unavailable`, `invalid_response`, `busy`). At most 512 B |

- **The phone reads first** (since 1.2, no wire change). The phone runs the shared reader itself; a candidate goes out
  only when it could not tell. A message it read, with or without a code, is never sent. A code it found joins the broker
  like a Mac's `codes.found`. An agent sees fewer candidates and nothing else changes for it.
- **When the phone sends one.** For a notification from the default SMS app that is not hidden, not a summary and
  not a call, and whose text passes the shared gate: only while some agent has Read codes on, no connected Mac reads
  codes for this phone (a Mac with `sms_codes_draft1` that this phone forwards notifications to, with or without the
  mirror), and a connected agent advertised the key with Detect codes on. It goes to exactly one agent: the one the owner
  gave Detect codes first (device IDs are chosen by the devices, so they never decide), at most 60 an hour per agent
  (taken when it is picked) and 20 waiting in all. The same notification with the same text is sent once in two
  minutes. Only the phone switches Detect codes; a Mac's `agents.grant_set` for it is refused.
- **What the phone takes back.** One `codes.detected` per candidate, from the agent it went to, within 30 seconds,
  while Detect codes is still on. For `found`, the phone runs its own guard on the code against the text it sent
  (links and copyright years blanked); a refused code is logged as `codes.detect` `invalid` and dropped. The service
  is the phone's (`sender`, its service key, or the sender lowercased for a number); the agent cannot name one. The
  code then joins the broker like a Mac's `codes.found` (`via` `sms`).
- **The agent.** Takes candidates only from a peer paired as a phone that has not sent `agent.hello` in the current session. Reads with the
  shared reader on its own thread (at most 4 at once, `busy` beyond), budget 20 seconds, and answers; it never stores or logs the text or the code. A candidate without the grant in its latest
  map, or without a model, is answered `failed` (`not_configured` or `model_missing`).
- **Audit.** The phone writes `codes.detect` `delivered` with the app's name for each candidate it sends ("Read a code
  message"); the agent writes `codes.detect` with the outcome and the app in its own log.
- **Readers.** `codes.result` `readers` counts connected Macs that read codes and send them back (the mirror),
  connected agents with Detect codes on, and the phone itself while it has its reader and Android shows it code messages.

### Audit

The phone keeps an activity list per agent device: at most 2,000 entries or 90 days, in an owner-only
file excluded from backups and diagnostics, exportable as JSON and clearable. An entry is `at`,
`action` (`pair`, `grant.change`, `grant.request`, `grant.expired`, `notify`, `ask`, `answer`, `ring`,
`ping`, `battery`, `clipboard.set`, `clipboard.request`, `files.receive`, `codes.read`, `codes.detect`, `forget`),
`outcome` (`ok`, `delivered`, `answered:<option>`, `declined`, `dismissed`, `expired`, `rate_limited`,
`not_granted`, `invalid`) and optional `detail`: the title for notify and ask (at most 120 characters),
file names and total size for files, the service and count for codes, the grant and window for grant
changes. Never clipboard content, answers' text, codes or notification text. The agent keeps its own
log (agent-cli.md section 9).

## Draft: fast transfers and the speed test (`files_fast_draft1`)

**Draft, edition only.** Why and what it measured: [transfer-speed.md](transfer-speed.md). Peers without the key
keep everything in [Files](#files-filesv1) above: 24 KiB chunks as base64 inside JSON and at most 64 chunks
unacknowledged.

### Negotiation

`features.update` gains the boolean key `files_fast_draft1`. It is a capability, not a setting: both apps advertise
it whenever they support it, and use it only on a protocol 2 session (envelope tags on, see
[Pairing flow](#pairing-flow)); on a protocol 1 session every chunk stays JSON whatever the map says (the Mac can turn it off for a test with `defaults write in.roundrobin.bridgey
transfers.fastOff -bool true`). Fast transfers are used with a peer only while its latest map shows the key `true`. A
sender decides once, when a transfer starts, and keeps that form for the whole transfer; a peer that supports the key
reads binary frames for the rest of the session even if a later map shows `false`.

### Binary frames

Binary frames travel on the session's byte stream wherever it runs: the TCP socket on the local network, or stream 0
of a Connect anywhere tunnel (a tunnel session is always protocol 2). Once a session is authenticated on protocol 2, a client that supports the key also reads **binary frames** between
JSON frames. A
binary frame starts with the byte `0xB1`, which cannot start a JSON frame (`{` or whitespace) and is not a valid
first byte of UTF-8 text, so a peer without the key would close the session instead of misreading it. Before
authentication the byte is just an invalid JSON frame, as it always was. Integers are big-endian.

| Bytes | Field | Rule |
| --- | --- | --- |
| 0 | marker | `0xB1` |
| 1 | kind | `1` file chunk, `2` speed test bytes; another kind is skipped whole once its tag verifies, and the session stays |
| 2 to 5 | length | of what follows, 1 to 1,048,677; anything else closes the session |
| 6 | ID length | 1 to 64 |
| 7 to 6+L | ID | printable ASCII (0x21 to 0x7E): the transfer ID exactly as in `files.offer`, or the test ID |
| next 8 | sequence | 0 to 2^53-1 |
| next 12 | nonce | AES-GCM, random per frame |
| rest | ciphertext and tag | plaintext 1 to 1,048,576 bytes, then the 16-byte tag |

**Authentication under protocol 2.** JSON frames carry an envelope tag; a binary frame needs none, because its
AES-GCM tag already authenticates everything in it, under the frame key HMAC-SHA-256(session key,
`bridgey-fast-frame-key-v2`) (kept apart from the session key, as the envelope key is), and the associated data binds what the
envelope tag binds: it is length-prefixed exactly like the envelope tag input (each field a 4-byte big-endian length
and its UTF-8 bytes) and holds `bridgey-fast-frame-v2`, the **sending device's ID**, the kind (decimal), the ID and the
sequence (decimal). So a frame cannot be moved to another transfer, position or kind, nor reflected back to the device
that sent it (its own ID is not the sender the receiver checks), and nobody without the session key can make one.
The session key is fresh for every session, so a frame cannot be replayed into another one.

**Replay.** Binary frames do not enter the `messageId` window. Each side remembers, per kind and ID, the highest
sequence it took (for the 256 most recently used IDs, so a long transfer is never forgotten while short ones come and
go) and drops a frame that does not raise it; file transfers additionally require the next sequence exactly, as JSON
chunks always did, and only from the device the transfer is with.

**Bad frames.** A binary frame of any kind that fails its tag, is malformed inside its body or is a replay is dropped
and counted
with the frames dropped for a bad envelope tag; 16 close the connection, as for JSON. A header with a length outside
1 to 1,048,677 closes the session at once, because the stream can no longer be split into frames.

### Files over binary frames

Between two peers that show the key, **every** `files.chunk` (single files, folders, Phone files downloads and
uploads, clipboard files) is a binary frame of kind 1 instead of the JSON message. Everything else about files stays:
`files.offer`, `files.accept`, `files.complete` and the cancels are JSON as before.

- **Chunks** are up to 1 MiB; senders use 256 KiB.
- **Every chunk is acknowledged** with the existing outer `files.chunk.ack` (cumulative), in both directions and for
  single files too (the Mac did not acknowledge single files from the phone before).
- **The window is counted in bytes** and follows the link: it starts at 2 MiB, doubles while acknowledgements come back
  within 20 ms of the lowest round trip seen in the last 10 seconds, grows by about a chunk per round trip up to 40 ms
  over it, and shrinks to 70% (at most once per round trip) beyond that, between 512 KiB and 32 MiB. So a transfer
  fills the link while at most about 40 ms of file data waits in front of a clipboard update, a notification or a call
  (a delay-based controller in the spirit of LEDBAT, RFC 6817). A sender with nothing unacknowledged may always send
  one chunk.
- Receivers keep their limits: a chunk over 1 MiB, a gap in the sequence or more bytes than offered fail the file
  exactly as before.

### Speed test

Settings > Developer and experimental > Transfer speed (hidden until the version is tapped five times) on both apps. Either side starts; one test at a time per device. All JSON
plaintexts are UTF-8, `version: 1`, at most 1,024 bytes; test IDs are UUIDs and compare lowercased; an undecryptable or
malformed speed message is dropped and the session stays.

1. `speed.start` (encrypted) carries `testId`, `seconds` (2 to 15; the apps use 7) and `link`, the sender's own view of
   its network: `platform`, `network` (`wifi`, `ethernet`, `hotspot` when the phone is the Mac's access point, or
   `other`), and where readable `band` (`2.4`, `5`, `6`), `linkMbps` (transmit rate), `standard` (4 to 7 for Wi-Fi 4
   to 7) and `widthMhz`, plus on phones `lockHeld` and `screenOn`. No network names, addresses or device names.
2. The other side answers `speed.ready` (encrypted) with `status` `ready` (and its own `link`), `busy` or `disabled`
   within 5 seconds.
3. Ten outer-only `speed.ping` (`transferId` the test ID, `sequence` 1 to 10, 30 ms apart) are echoed at once as
   `speed.pong`; the idle round trip is their median.
4. The side that started sends binary frames of kind 2 (256 KiB of zeros, encrypted like file chunks) for `seconds`,
   paced by the window above; the other side answers each with an outer-only `speed.ack` and drops the bytes. Then
   `speed.turn` (encrypted, with what it measured), and the other side sends for `seconds` and finishes with
   `speed.done` (encrypted, with its measurement).
5. The side that started sends `speed.result` (encrypted): `forwardBytesPerSecond` (from it), `backBytesPerSecond`,
   `roundTripMs` and `loadedRoundTripMs` (the acknowledgements' smoothed round trip while sending), so both apps show
   the same result. Throughput counts acknowledged bytes after the first second.

Either side may send the outer-only `speed.cancel` (`transferId` the test ID) to stop: Stop, 5 seconds without an
acknowledgement or without test bytes, a disconnect or a failure. While a test runs the phone holds its Wi-Fi
power-save lock (below), as for transfers.

### Wi-Fi power saving on the phone

While any transfer or a speed test runs, the phone holds a low-latency Wi-Fi lock (Android 10 and later), a
high-performance one (Android 13 and older) and a partial wake lock, and lets them go two seconds after the last one
ends. Android applies the low-latency lock only while the screen is on and Bridgey is in front, so with the screen off
Wi-Fi power saving can still slow a transfer; the speed test reports `screenOn`.

## Draft: resuming files (`files_resume_draft1`)

**Draft, edition only.** Design and trade-offs: [file-resume.md](file-resume.md). Built in the session client
(`rust/client`, used by Windows and iOS), the Android app, the Mac app and the agent CLI. Shared vectors:
`protocol/test-vectors/files-resume-v1.json`. Peers without the key keep [Files](#files-filesv1) as it is: an
interruption deletes the partial file and a retry sends every byte again.

### Negotiation

`features.update` gains the boolean key `files_resume_draft1`. Like `files_fast_draft1` it is a capability, advertised
whenever a client supports it, and used only on a protocol 2 session (envelope tags on). A sender marks an offer
resumable only while the receiver's latest map shows the key; a receiver answers `files.resume` only to an offer marked
resumable, from a peer whose latest map shows the key, while its own map shows it too.

### Which partial an offer resumes

Every attempt is a new transfer: a fresh `transferId`, sequences from 0, and the replay and ownership rules of any
transfer. An attempt is linked to a partial by its content, as the offer states it, and by who sent it, as the session
authenticated it. The receiver resumes a partial only when all of these hold:

- it came from the same device (the authenticated device ID, never a name or an address);
- the offer's `size` and `sha256` are the partial's (senders hash the file before every offer, so the SHA-256 always
  describes the file as it is now);
- it lies in the folder the receiver saves files to now;
- no other transfer is using it.

A sender never names a partial, a path or an earlier transfer.

### Messages

1. `files.offer` gains `resumable: true` (an edition extension older receivers ignore) on a single file larger than
   1 MiB (1,048,576 bytes) without `purpose`, between two peers that show the key.
2. The receiver looks for its partial (rules above). Without one, or when the partial's bytes no longer match its
   record (below), it answers `files.accept` as always and the file comes from byte zero. With one whose bytes check
   out it answers `files.resume` instead: encrypted, with `messageId` and the outer `transferId`, plaintext at most
   1,024 bytes, `{version: 1, transferId, offset, prefixSha256}`. `offset` is its verified length: a positive multiple
   of 1 MiB not above `size`, or `size` itself. `prefixSha256` is the base64 SHA-256 of the file's first `offset`
   bytes.
3. The sender compares `prefixSha256` with the SHA-256 of its own file's first `offset` bytes. It keeps that hash at
   every 1 MiB boundary from the pass that hashed the file for the offer, so this needs no second read of the file
   (reading the prefix again gives the same answer). It answers `files.resume.ack`, encrypted like `files.resume`:
   `{version: 1, transferId, offset, reason?}` with the receiver's `offset` when the two hashes are equal, otherwise
   `offset: 0` and `reason` `mismatch` (the hashes differ), `invalid` (the `files.resume` broke a rule above) or
   `unreadable` (the sender could not seek its file). A receiver treats any other reason like these: 0 is 0.
4. Chunks follow from that offset: `files.chunk` messages or binary frames, `sequence` from 0, carry the bytes from
   `offset` on, under the same `transferId`, paced and acknowledged as any transfer. `files.complete` follows as
   always; with `offset` equal to `size` it follows at once, without chunks. The receiver continues its running
   SHA-256 from the verified prefix and saves the file only when the whole file's SHA-256 is the offer's. With
   `offset: 0` the receiver empties the partial and takes the file from byte zero. A `files.resume.ack` with any other
   offset, or a chunk before it, makes the receiver cancel the file (`files.cancel`) and delete the partial.
5. A sender waits up to 120 seconds for the answer to a resumable offer, because the receiver first reads up to
   10 GiB again (256 GiB with [large files](#draft-large-files-files_large_draft1)); other offers keep their timeout. A
   receiver allows the same for `files.resume.ack`.
6. While it reads its partial again the receiver sends `files.resume.wait` (outer only: `sessionId` and the offer's
   `transferId`) every 30 seconds, and each one starts the sender's 120-second wait again. So a read that takes
   longer than the window (a large partial on slow storage) never makes the sender give up and send `files.cancel`,
   which would delete the partial (a cancel always does, below), and the next attempt would time out the same way. A
   sender ignores `files.resume.wait` for anything but its own offer still waiting for an answer; on a protocol 2
   session its envelope tag authenticates it like any outer message.

A `files.resume` or `files.resume.ack` that fails decryption closes the session, as any `files.*` message does; one
that decrypts but breaks the rules falls back as above. Apps that retry on reconnect (below) send a new offer; nothing
on the wire marks a retry.

### Keeping a partial

The receiver keeps the partial of a resumable file when the session ends without a cancel: a disconnect, a timeout,
either app quitting or being stopped. It deletes it, as today, on `files.cancel` from either side, a failed whole-file
check, a chunk that breaks the rules, a storage error, or when its person forgets the device.

- **Record.** A small record in the app's private storage, never beside the received files: the sender's device ID,
  the offer's `size`, `sha256` and name, where the partial is, the verified length and the SHA-256 of those bytes, and
  when it last grew. The partial stays where it was being written (session client: the hidden `.bridgey-<uuid>.part`
  in the receive folder; Android: its pending MediaStore entry; Mac: its `.bridgey-part`), never shown or opened for
  the person.
- **Verified length.** Only whole 1 MiB blocks, or the whole file, and only bytes already on stable storage: the
  receiver syncs the partial before it writes a record that names them. While a resumable file comes in, the record
  follows it every 64 MiB; when the session ends, the receiver syncs and records all it has. A crash loses at most the
  bytes since the last record, and bytes past the record are cut off before a resume. `files.chunk.ack` stays flow
  control and says nothing about stable storage.
- **Read again before use.** Before it answers `files.resume`, the receiver reads the recorded length of the partial
  again and compares its SHA-256 with the record, off the thread that runs the session. A partial that is missing,
  shorter or different (damaged, or changed by something else) is emptied and the file comes from byte zero. A record
  is never taken as proof of what is on disk.
- **Limits.** A partial lives until 24 hours after it last grew (the folders journal's window). At most 4 per device,
  and 16 and 20 GiB of verified bytes in all; a new one pushes out the oldest not in use. When the app starts it
  deletes partials that expired, have nothing verified (a record is written as a resumable file starts, so a crash
  leaves nothing behind), or whose file is gone or shorter than its record. A receiver may keep less; keeping less
  only means more files start from zero.
- **Source changed.** An offer from the same device with the same name but another `size` or `sha256` means its source
  changed: the partial of the old content is deleted at once, since it can never be finished, and the new file comes
  from byte zero.
- **Where the apps keep them.** Android: the pending MediaStore entry in `Download/Bridgey` it was writing, reopened
  with mode `"rw"` (never `"w"`, which may truncate) and its URI in a private record file; pending entries there that
  no record names are deleted at start (a process death used to leave them behind). Mac: the `name.bridgey-part`
  beside the name it was given, reopened for update and cut to the recorded length, its record in Application
  Support; the final name is chosen when the file is saved, never overwriting.
- **Retrying on reconnect (apps).** Android and the Mac send interrupted single files again by themselves when the
  device reconnects within the 24 hours, as folders resume (Settings > Files, "Resume interrupted files
  automatically", on by default). So does the session client (`auto_resume`, on by default). The list of what waits is
  on the sender's disk, so this also works after it restarted.

### Resuming inside folders

A folder transfer resumes from its journal and `completedBitmap` ([Folder transfer](#folder-transfer)): finished files are
not sent again. With this key at both ends, on a protocol 2 session, it also goes on inside the file that was cut off, and
a file that changed at its source meanwhile no longer stops the folder.

1. A sender that resumes a folder marks `folders.offer` with `resumable: true` next to `resume: true`. Without the mark the
   receiver answers as it always did (it deletes the interrupted file and asks for the manifest it knows), so a peer from
   before this never meets anything new.
2. **Changed files.** The sender looks at every file that has not arrived yet. One whose size or change time moved is
   hashed again, and the manifest gives its new `size` and `sha256`. Types, paths and their order stay as they were, so
   every index keeps its meaning. A receiver takes a marked offer when its journal has that folder from that device and the
   manifest is the one it knows, or has the same layout: SHA-256 over `"folder-layout-v1\n" + rootName + "\n"` followed,
   per entry, by `type \0 path \n`. Anything else is `resume_unavailable`. The sender may then offer the manifest it first
   sent, once: files that changed fail as `source_changed`, as before.
   Files the journal says are done stay done, whatever the new manifest says of them. A file never replaces one that
   arrived earlier in the same transfer.
3. **The interrupted file.** The receiver keeps its partial under the rules of [Keeping a partial](#keeping-a-partial),
   with its entry, size, SHA-256, verified length and prefix SHA-256 in the folder's journal. For a marked offer it reads
   those bytes again. When they match, and the manifest still gives that entry the same size and SHA-256, `folders.accept`
   carries `partial` `{entry, offset, prefixSha256}`: `entry` is a manifest index and `offset` follows the rules of
   `files.resume` against that entry's `size`. Otherwise the partial is deleted and `partial` is null or missing.
4. While it reads, the receiver sends `files.resume.wait` with the folder's transfer ID outside, at once and then every 30
   seconds. Each one gives the sender's wait for the first answer 120 seconds from then, instead of 15.
5. The sender checks the prefix against its own file. When it matches, that entry's `files.offer` carries `offset` with
   the agreed value, and chunks start there with `sequence` 0. Without `offset` the entry comes from byte zero and the
   receiver deletes the partial. An `offset` that is not the receiver's for that entry fails the entry
   (`folders.entry_failed`, `invalid_message`). The whole file's SHA-256 is checked before it is saved, as always.
   A `partial` that breaks the rules is read as null.

A folder that stalls while the session stays up is interrupted the same way, without `files.cancel`.

**Cancelling something that waits.** `folders.cancel` for a folder that is interrupted, from the device that sent it, deletes
the journal and the partial; `files.cancel` with the `transferId` of a single file the receiver kept a partial of deletes
that partial. A sender cancelled while the other device is away sends it once when that device is back, within the 24 hours.
A receiver that does not know the ID acknowledges it, as it always did.

The vectors `folderAccept`, `entryOffer`, `folderLayout` and `folderResume` pin these rules.

### Security

- Authenticated protocol 2 sessions only. Both messages are encrypted and pass the replay window: a prefix hash tells
  something about the file, so it never travels in the clear.
- The receiver takes no path, name or size from the peer to find a partial. It matches by the authenticated device and
  the content the offer states, in its own receive folder, so a peer reaches only partials it sent itself.
- The receiver decides the offset, from bytes it read again and checked against its private record. The sender can
  accept that offset or start from zero, nothing else.
- The sender skips bytes only when the receiver shows it holds them: the prefix SHA-256 must equal its own.
- The whole file's SHA-256 is checked before the file is saved, as for every file. Resuming adds no way to save bytes
  that do not match the offer.
- Partials and records are bounded in number, bytes and time, and go with a cancel or when the device is forgotten.

## Draft: large files (`files_large_draft1`)

**Draft, edition only.** Single files over 10 GiB, up to 256 GiB. Built in the session client (`rust/client`, used by
Windows, Linux and iOS), the Android app, the Mac app and the agent CLI. Shared vectors:
`protocol/test-vectors/files-large-v1.json`. Peers without the key keep the 10 GiB limit of [Files](#files-filesv1).

### Negotiation

`features.update` gains the boolean key `files_large_draft1`. Like `files_resume_draft1` it is a capability, advertised
whenever a client supports it, and used only on a protocol 2 session. Large files are on with a peer while its latest
map shows the key as JSON `true` and this end's own map shows it too. The key gates no messages and no fields: only how
large a file may be.

### The limit

- With large files on, a single-file `files.offer` (no `purpose`, no `folderTransferId`), resumable or not, may have a
  `size` of up to 256 GiB (274,877,906,944 bytes). Otherwise the limit stays 10 GiB.
- Clipboard items and folder entries keep 10 GiB. Their limits are frozen with `clipboard_files_draft1` and
  `folders_draft1`. A folder skips a file over 10 GiB and counts it as `tooLarge`; such a file can still go on its own.
- Senders check a file's size against the limit that applies before they hash it, so an oversize file fails at once and
  the app names the limit ("Too large: Bridgey sends files up to 10 GB", or 256 GB). The size is checked again after
  hashing: a file whose length changed meanwhile, such as a download still running, is not offered ("The file changed
  while Bridgey was reading it. Try again when it has finished.").
- Receivers check every offer against the limit that applies, as they did against 10 GiB, and refuse one over it as
  before.
- Nothing else changes. Chunks, binary frames, the byte window, acknowledgements, resuming and the stall rules work by
  position and progress, not by a file's total size.

### Why 256 GiB

| Concern | At 256 GiB |
| --- | --- |
| Block hashes a sender keeps to answer `files.resume` (one SHA-256 per MiB) | 8 MiB of hashes; Android and the Mac keep each as a small object, so a few times that |
| Hashing before the offer | About 2 minutes at 2.2 GB/s (CryptoKit SHA-256 on an Apple M4, measured on 4 GiB); an 18 GB film takes about 8 seconds. A slow disk sets the pace: about 30 minutes at 150 MB/s. The person sees Preparing and can cancel |
| Free space on the receiver | Unchanged: the file, what files already arriving still need, and a margin (64 MiB on the apps, the inbox floor on the CLI), checked at the offer |
| Re-reading a kept partial before a resume | Can take longer than 120 seconds; `files.resume.wait` keeps the sender waiting for as long as the read lasts |
| Kept partials (20 GiB in all) | A partial larger than that is kept while it is in use and until another resumable file needs the room |
| Android storage | `Download/Bridgey` through MediaStore lives on shared storage (ext4 or f2fs), which has no file size limit near this |
| What people send | 4K films (50 to 100 GB), Blu-ray images (up to 100 GB) and virtual machine disks fit with room to spare. A larger limit would add hashing time and memory for files people rarely move between a phone and a computer |

## Draft: parallel files (`files_parallel_draft1`)

**Draft, edition only.** Several single files at once, so a batch of small files is not held up by a round trip per
file (the offer and `files.accept`, then `files.complete` and its acknowledgement, each wait a full round trip). Peers
without the key keep sending one file at a time, as [Files](#files-filesv1) says.

### Negotiation

`features.update` gains the boolean key `files_parallel_draft1`. It is a capability, like `files_fast_draft1`: clients
advertise it whenever they support it. Parallel files are on with a peer while its latest map shows the key as JSON
`true` and this end's own map shows it too. It works on any session; the shared byte window below applies where
binary frames do (protocol 2). The key adds no messages: only the detail of the `busy` refusal below.

### Sending

- With parallel files on, a sender keeps up to **4 single files** in progress to that peer at once. A file is in
  progress from its `files.offer` until it completes, fails or is cancelled (its `files.complete.ack`, a refusal, a
  `files.cancel` either way, or the session ending). The rest wait in the local queue, and offers still go out in queue
  order: the next one as soon as fewer than 4 are in progress.
- Single files only: `files.offer` without `purpose` and without `folderTransferId`. Clipboard files and folder
  entries keep their own rules (a folder already lets 32 files await `files.complete.ack`, with chunks of different
  files never interleaving).
- Each file keeps its own transfer ID, sequence numbers, acknowledgements, cancel, resume (`files_resume_draft1`) and
  size limit (`files_large_draft1`). Cancelling, failing or retrying one never touches the others.
- Chunks of files in progress may interleave on the session. Under `files_fast_draft1` the byte window is the peer's,
  shared by its files in progress: their unacknowledged bytes together stay within it, so parallel files add no
  queueing delay in front of a clipboard update, a notification or a call. A file with nothing unacknowledged may
  always send one chunk. Without `files_fast_draft1` the 64 unacknowledged JSON chunks are counted per file, as before.
- Senders may hash queued files ahead, at most 4 at a time.

### Receiving

- A receiver with parallel files on accepts up to 4 single files from one peer in progress at once, each written,
  verified and named on its own, as before. Free space is checked per offer against what the files already arriving
  still need, as it already is.
- Folder entries and clipboard files are counted apart from these 4.
- A further offer while 4 are in progress is refused with the outer `files.cancel` for its transfer ID, carrying the
  encrypted detail `{transferId, code}` with `code` `busy`. Android and the `bridgey` command refuse the same way with
  `insufficient_space` when there is no room (Android adds `neededBytes` and `freeBytes`). Never with
  `files.rejected`, which a Mac reads as Files being off and stops its whole queue on. The sender ends that file as
  for any cancel; a client that ignores the detail loses nothing.
- A receiver may also cap files across all its peers (Android takes 8 in all), so a sender within its 4 can still be
  refused `busy` while several devices send to the same receiver.

## Draft: guests (`guest_draft1`)

**Draft, edition only.** A guest is a device paired for a while: it may send files, links and text, and receive what the
person sends to it. When the time is up the link closes and its record and key are deleted. Everything here is enforced
by the side that chose guest, on its own, so it holds with a peer that is older, broken or hostile.

### Choosing

- A guest is an ordinary first pairing: the same commitment, the same six digits, the same confirmation on both
  screens ([Pairing flow](#pairing-flow)). Next to the code each person can choose guest for their own side, for 1 hour,
  4 hours or until midnight. Nothing in the pairing messages says so.
- The time starts when the session authenticates. It is at least a minute and at most 24 hours, also after **Extend**,
  which adds an hour.
- The trust record gains `guest` (a Boolean; a record without it is a permanent device) and `expiresAt` (Unix ms), with
  `ownEndsAt` and `peerEndsAt` (the end each side chose; `expiresAt` is the earlier) and `guestSeenAt`. Rust and the Mac
  keep guests in a list of their own in the file, `guests`, which an older build skips.
- Pairing again with a code starts over. Choosing guest drops what the device had here (its switches and the Connect
  anywhere secret); not choosing it makes a guest permanent.

### What a guest link carries

An allow list, checked for every message in both directions before it is decrypted or sent. Anything else is dropped and
the session stays; a `files.offer` outside the list is answered `files.rejected`.

| While | Kinds |
| --- | --- |
| Open | `heartbeat.*`, `features.update`, `files.offer`, `files.accept`, `files.chunk`, `files.chunk.ack`, `files.complete`, `files.complete.ack`, `files.rejected`, `files.cancel`, `files.cancel.ack`, `quick.request`, `quick.result`, `guest.*`, `pairing.cancel` |
| In the grace period | The same without `features.update`, `files.offer`, `files.accept`, `quick.*`, `guest.text`, `guest.text.ack` and `guest.wait` |
| Over | Nothing: the session closes. `guest.state` with 0 may still leave |

- `features.update` to a guest shows `files`, `links`, `guest_draft1`, `files_fast_draft1` and `files_parallel_draft1`, and
  every other key as `false`. The guest's own map is read the same way, so nothing starts for it.
- A guest's offers are single files: folders, clipboard files, resuming and files over 10 GiB are off.
- `quick.request` is taken for `links` only, and `open` counts as `offer`: a guest's link never opens by itself.
- Binary frames are file chunks only.

### Files, links and text

- Each file waits for the person, for 120 seconds, unless they chose **Accept all** for this guest. At most 4 wait at once;
  a further offer is refused `busy`. The receiver sends `guest.wait` for a waiting offer, and the sender then waits up to
  130 seconds instead of its usual time. A refusal is `files.cancel` with the encrypted detail `code` `declined`.
- Limits per guest link: 2 GiB a file, 200 files and 10 GiB in all, counted by offered size when a file is accepted. They
  outlast a reconnect. A file over them is refused with `code` `guest_limit`, also with Accept all on.
- `guest.text` carries text to read, copied only by the person there. Links and texts together: 20 a minute.
- These limits bind the guest. The guest's own side takes files from the device that chose it as from any paired device.

### Ending

- From the end time nothing new starts, and offers nobody accepted end. A file already moving may finish within
  **120 seconds**. Then, or at once when nothing is moving, the session closes and the record goes.
- **End now** skips the grace period. The side that ends it sends `guest.state` with `secondsLeft` 0 first.
- Afterwards the device is a stranger: its reconnects get `pairing.cancel` with `not_trusted`, and it must pair again.
- **The clock.** While Bridgey runs, guest time is the wall clock but never runs backwards: a counter that includes sleep
  makes up for a clock that was moved back. A clock moved forward ends a guest early. At start a guest is deleted when its
  time is over, when the clock is more than 2 minutes behind `guestSeenAt` (written once a minute), or when its end is more
  than 24 hours away.

### `guest.state` and peers

The side that chose guest sends `{"version": 1, "secondsLeft": n}` as its first message on every session, before
`features.update`, and again after Extend. The receiver becomes a guest link too: it applies the same allow list, shows
the time left, ends at the same time and deletes its record. When both people chose guest, the earlier end holds.
`guest.state` can only take away what the sender had there, so it needs no confirmation.

A peer without the key ignores the message, as every version does with a kind it does not know. It sees a device with
Files and Links on and everything else off, which later stops answering. It gives up on a waiting file in its own time
(10 seconds on Android 1.1) and the person can send it again. It cannot send `guest.text`.

### Same network only

A guest session runs on a direct TCP socket, never a tunnel, and the peer's address must be private or link-local, or in
this device's own subnet (the first 24 bits of IPv4, 64 of IPv6). Tailnet addresses are refused. `connect.*` is not on
the list, so a guest never gets a pair secret. A pairing from elsewhere confirmed as guest fails and stores nothing.

`protocol/test-vectors/guest-v1.json` pins the allow list, the clock, the start check, the limits, the addresses and the
payloads for Android, the Mac and `rust/client`.

## Draft: files between machines (`machine_files_draft1`)

Files and folders between two installs of the `bridgey` command that belong to one person, to and from a chosen
folder (docs/cli-machines.md). Two kinds, `machine.request` and `machine.response`, set up a batch. Its files then
travel as ordinary `files.offer` transfers. The apps never show the key and never see either kind.

### Negotiation

An install shows `machine_files_draft1` only after `bridgey setup` was run on it. The key gives no permission. What a
peer may do is in the trust record of the machine that is asked, and only a person at that machine changes it.

### Messages

Both kinds are encrypted, go in both directions and use the messageId window. A plaintext is at most 45,056 bytes, so
the frame stays under 65,536 with base64 around it. Lists are cut to fit.

- `machine.request`: `{version: 1, id, op, ...}`. `id` is a UUID.
- `machine.response`: `{version: 1, id, ok: true, last, ...}`, or `{version: 1, id, ok: false, last: true, error: {code,
  message}}`. With `last` false more parts follow. An empty part says that the other end is still working. The asker
  gives up on a request after 90 seconds without a part.

The receiver checks every request in this order: machines are enabled here, the peer is a trusted machine here, the
access the op needs (`write` for a put, `read` for a get and a list), then the folder policy. It reads its settings again
for each request and for each file. Settings it cannot read refuse everything. A `list`, `put` or `get` it refuses leaves
a line in its log, at most 10 a minute for each machine.

| `op` | From | Fields and answer |
| --- | --- | --- |
| `list` | asker | `path`, `cursor?` → `entries: [{name, kind, size, mtimeMs, exec, blocked?}]`, `next?`. `kind` is `file`, `dir`, `link` or `other`. `next` is an opaque cursor for the next page, at most 1,024 characters. A page with a `next` has at least one entry, and an asker stops after 1,000 pages |
| `put` | sender | `batch`, `dest`, `single`, `sourceKind`, `sourceName`, `trailingSlash`, `ifExists`, `files`, `bytes`, `resume` → `root`, `ifExists`, `resumed` |
| `entries` | sender | `batch`, `seq`, `last`, `entries: [{i, path, kind, size, mtimeMs, exec}]`, at most 500 → `plan: [{i, do, sha256?, renamed?, code?}]` |
| `same` | sender | `batch`, `i: []` → nothing |
| `finish` | sender | `batch` → parts with `unsaved: [[i, code]]`, then `saved`, `bytes`, `skipped`, `renamed`, `failed: [{path, code}]`, `failedMore`, `failedOther` |
| `get` | asker | `batch`, `paths`, `exclude` → once the batch is over: `files`, `bytes`, `skipped`, `left`, `closed: [path]`, `closedMore`, `unlisted`, `failed`, `failedMore`, `failedOther` |
| `cancel` | either | `batch` → nothing |

`failedMore` counts failures that `failed` has no room for. `failedOther` says that at least one failure, listed or not,
has another code than `exists`. `left` counts links and special files. `closed` names protected places in a folder that
was asked for. `unlisted` counts failures of files that never got into `entries`.

`list`, `put` and `get` may carry `caller`, the calling program in one word. It goes into the other machine's log and
nowhere else.

### A batch

1. **`put`** settles the place, as `cp -r` does. Into a folder that is there, or a `dest` with a slash at the end, the
   source keeps its name. Otherwise a single source takes the last name of `dest`. Missing folders are made.
2. **`entries`** lists files and folders in order: `seq` and `i` count up without gaps, and a folder comes before what is
   in it. Every `path` begins with its source's name. Up to four of these messages may be on the way at once.
3. The receiver answers each entry: `send`, `skip` (same size and time, or a folder), `hash` (same size and another time:
   `sha256` is of the file it has, and only a machine that may read there gets it), `exists` (a different file, and `ifExists` is `error`) or `refused` with a `code`.
4. The sender compares the hashes and names the equal ones in `same`. A different one goes by `ifExists`.
5. Each wanted file goes as `files.offer` with one more encrypted field, `machine: {batch, i}`. Up to four are on the way
   at once and share one window. The receiver places the file by its entry and ignores the offer's name.
   For these files `files.complete.ack` says that the file arrived and matches its hash. It does not say yet that the file
   is saved.
6. **`finish`** closes the batch. Its answer is the only one that says files are saved. Before it answers, the receiver
   puts the bytes of every file on the disk, then gives the files their names, then puts the names on the disk. It may
   hold small files back as partials and do this for many of them at once. `unsaved` names entries that arrived and could
   not be saved. A sender that did not hear the answer asks again: a receiver keeps the last 32 answers.

An offer the batch did not ask for is refused with `files.cancel` and an encrypted `code`: `unknown_batch`, `not_asked`,
`busy`, `exists`, `file_changed`, `denied` or one of the plan's codes. `saved` says that the file already came and only
its confirmation was lost.

A `get` turns this round. The owner of the files sends the `put` for the batch the asker named, without `dest`. The asker
takes it only while its own command waits for that batch from that peer. The folder, `ifExists` and the names at the top
are the asker's. Both ends work the name out from the path that was asked for: its last part, or `home` for the home
folder. Anything else in the owner's `put` is ignored or refused.

### Rules for the receiver

- A path is UTF-8, at most 1,024 bytes and 64 names of at most 255 bytes. No name is empty, `.` or `..`, or has a control
  character.
- Two entries for one name are refused, not merged. Letter case and Unicode form make no difference, on every system.
- An entry whose folder was refused is refused.
- For a put, every folder goes through the policy again, with its links resolved. For a get, no link beneath the chosen
  folder is followed.
- A file is written as a hidden partial in its folder and gets its name only when its SHA-256 matches. The name is taken
  in one step that fails when something is there, unless the plan said to replace that file.
- The modified time is kept. A file that replaces another one takes over its permission bits. A new file in the home
  folder is 0600, or 0700 when its owner may run it, and a new folder is 0700. Elsewhere both follow the person's umask.
  Setuid, setgid and sticky never come along.
- A file is refused with `insufficient_space` when less than 2 GiB would stay free, or 1% of the disk where that is less.
- A name such as `.bridgey-<uuid>.part` belongs to the receiver's partials and is refused in a list.
- At most 200,000 entries and 32 MiB of names in a batch, and 8 batches at once from one machine.

### When the session drops

The sender tries to reconnect for 60 seconds, and the receiver keeps the batch for 90. The next `put` has the same
`batch` and `resume: true` if the sender has the whole plan. `resumed: true` means that both go on from there. Otherwise
the list is sent again, and files that are there already are skipped. Files that had arrived and were not saved yet are
sent again. A file over 1 MiB continues from what the receiver
kept (Resuming files). After a `cancel`, or when a machine is forgotten, partials go at once.

A sender that compares very large files sends an empty `same` every minute, because a receiver ends a batch after an hour
without a request.

## Draft: Accounts and Continue with Tailscale (`account_draft1`)

**Not in any build yet:** `ACCOUNTS_ENABLED` in `rr-edition.properties` is 0, so the apps and the shared code are built without it.
Such a build does not advertise the key, sends no `account.*` message and answers none.

Status: **Draft, edition only.** Off until the person turns on an account or Continue with Tailscale. One implementation,
`rust/proto/src/account/`, called by every platform; vectors in `protocol/test-vectors/account-v1.json`, written by
`protocol/tools/account_vectors.py`, which shares no code with it.

A person's own devices keep a signed list of each other. The devices decide who is on it: every change is signed by a device
on the list or by the recovery key, and every device checks every signature. An account carries the list between devices in a
locked box on a server that cannot open it. Continue with Tailscale uses no server: the list goes from device to device, and a
computer asks its own Tailscale whether a new device belongs to the same person. In both, a person compares the six digits.

`features.update` gains `account_draft1`, set only while the device is on a list, joining, waiting for a check or trusted by
one device, and never to a server or a guest.

### Words

- **Device**: an identity made at first run: device ID and P-256 identity key, as pinned at pairing.
- **List**: a set of signed entries. **Listed**: on the list by the rules in [Who is listed](#who-is-listed). **Entry ID**: 32 bytes, SHA-256.
- **Scope**: `all` (All my devices, the default) or `device` (Only this device).
- **Box**: the list, settings and per-device data, locked with the **box key** in force.

### What the list promises

"Stolen" means that somebody can sign with a device's keys and chooses what they say, to whom and in what order. `rust/proto/src/account/hostile.rs` checks each promise on random hostile histories, and holds every attack that was ever found.

1. **Off is off.** Once a removal by a device that was ever on this list has reached a device, the removed one does not count there again, whatever it or anybody it brought signs. It comes back only by joining again, or with the recovery key.
2. **What it brought goes too,** unless the person who removed it said that it stays.
3. **The recovery key wins.** No device can add, replace or end one. A list started again with it is taken by every device of the old one, and has nobody on it but those the person named.
4. **No device can break or fill the list.** Whatever a listed device sends, the list can still be read, and every device that counts can remove it.
5. **Every copy agrees** once all have heard the same entries, in any order and in any portions.
6. **Adding is all a device can do quietly.** It cannot change what another device signed, take its place, or stop its removal from counting.

What it cannot prevent: a stolen device can take off every device it knows, once, and add devices until it is removed. If it takes off all others first, only the recovery key helps, or starting again. When it signs its own device off, or that of an accomplice, it can name a device that it shows only later: that one then appears as newly added, and is
removed like any other. A removal by one of the owner's devices leaves no room for this. A device that nobody else can reach goes on trusting it until it hears.

### Entries

Big-endian integers. No optional or trailing bytes: a reader refuses anything that is not exactly this.

```
entry   = u16 length || body || u16 length || signature || u16 length || cosignature
signed  = "bridgey-account-entry-v1" 0x00 || root ID (32 zero bytes for a root itself) || body
id      = SHA-256(signed)                         (the signature is not part of the ID)
body    = 0x01 || type u8 || at u64 (Unix ms) || fields
device  = device ID (16 bytes) || identity key (65, uncompressed P-256) || seal key (32, X25519) || write key (32, Ed25519)
          || platform u8 || u8 length || name (UTF-8, 1 to 64 bytes)
platform: 1 android, 2 ios, 3 macos, 4 windows, 5 linux. There is no number for a server or the bridgey command.
recovery= sign key (32, Ed25519) || seal key (32, X25519) || write key (32, Ed25519)
member  = SHA-256("bridgey-account-device-v1" 0x00 || device ID || identity key || seal key || write key || platform)
cosignature = by the recovery key a root names, over "bridgey-account-root-v1" 0x00 || id. Empty on everything else
```

| Type | Number | Signed by | Fields |
| --- | --- | --- | --- |
| `start`, a root | 1 | itself | device, 0x01 and recovery or 0x00, 16 random bytes |
| `reset`, a root | 2 | the recovery key of the root before | ID of that root, device, recovery (a new one), 16 random bytes |
| `add` | 3 | a device, or the recovery key | signer's member (32 zero bytes: the recovery key), device, 0x01 if a computer still has to check it over Tailscale, else 0x00 |
| `remove` | 4 | a device | signer's member, member, u8 count, IDs of the entries that stay (ascending, at most 24) |
| `check` | 5 | a computer | signer's member, member |

- A list is a list ID, its roots in order, and a set of entries: `list ID || root entries || entries by ascending ID`. The list ID is the ID of its first root ever, and stays when the list is started again.
- **Member** names one membership. A device makes new seal and write keys each time it joins, so one that comes back is somebody else to the list.
- **No entry says what its signer had seen, and no rule reads `at`.** A stolen device says what suits it, so nothing rests on its word. Order never matters.
- Devices sign with the identity key: ECDSA P-256 with SHA-256, DER, as in `pairing.confirm`. The recovery key signs with Ed25519.
- An entry with a version or type this build does not know refuses the whole list with `newer`. It is never skipped.

### Who is listed

1. **Ever**: whoever a chain of at most 8 adds leads to from the root, removals not looked at. An `add` with the mark leads on only with a `check` by a computer that is itself ever listed, and not by the device about itself.
2. **Off**: whoever a device that was ever listed has removed, for good. Nothing undoes a removal, also not removing the device that signed it.
3. **Placed**: whoever a chain leads to that leaves out what removed devices signed. An entry of a removed device still counts if **every** removal of it names that entry. (Three removals or more that name different ones: none counts.)
4. **Listed**: ever, placed and not off. **Waiting**: added by a placed device and still without its check. A waiting device can sign nothing.
5. **The recovery key** is in the root. Only a `reset` signed by it replaces it, and that starts the list again: nothing signed for the old root means anything under the new one. Every device of the old list takes it
   for that signature alone. Of two that were started again from the same root a device keeps the one it has and reports `conflict`.

So whatever a removed device signs afterwards, and whatever anybody it brought signs, can take devices off and never put one on.

**What is kept.** After every merge a device drops what the answer does not rest on. It keeps removals of devices that nothing leads to any more, so that such a device does not come back through an add somebody had not sent yet: at most 16 for each signer
that has a place, and 4 for all those together that it brought and that have none. What shows who signed a removal is kept whole.

**Limits.** 20 listed devices, 48 with a place including the removed ones. From 24,576 bytes, or 45 places, a device signs no more adds (`full`): start again with the recovery key. When somebody else goes over a limit (48 places, 262,144 bytes) a
device takes only removals and what shows who signed them, so filling the list never stops a removal. The stored list is only read, never judged again: no rule can lock a device out of its own state.

**What the remover signs.** `remove` asks which of the devices the removed one brought stay. The removal names their entries. One that stays but was brought by one that goes gets a new `add` by the remover. Every other one gets a removal of its own.

### Comparing two lists, and going back

Two lists are the same exactly when their `state` is: `SHA-256("bridgey-account-state-v1" 0x00 || the IDs of the root and all entries, ascending)`. `relation` in answers is what the other copy was:

| `relation` | Means | The core |
| --- | --- | --- |
| `same` | Same entries | nothing |
| `ahead` | It has more | takes them |
| `behind` | It has less | keeps ours, `write: true` for a box |
| `both` | Each has something | merges, `write: true` |

- An old box replayed by a server changes nothing on a device that has state.
- `rolledBack: true`: the box lacks entries that an earlier box from this server had. Write ours back. Show nothing the first time; if it happens again within a day
  say that the account on the server went back.
- Another list ID is `other_list`: refused. Never replace a list with it.
- A device restored with the recovery key alone has nothing to compare with. It shows the devices and `lastChange` first, and stays `unconfirmed` until it
  has compared with a listed device.

### Box and keys

```
box      = header || nonce (12) || AES-256-GCM(k, nonce, plaintext, aad = header)
header   = "BRGB" || 0x01 || key ID (32) || n u8 || n * wrap
wrap     = tag (8) || enc (32) || sealed (48)
key ID   = SHA-256("bridgey-account-key-id-v1" 0x00 || box key)
k        = HKDF-SHA256(box key, salt "", info "bridgey-account-box-v1", 32)
tag      = SHA-256("bridgey-account-wrap-v1" 0x00 || seal key || key ID)[0..8]
enc, sealed = HPKE (RFC 9180) base mode, X25519 / HKDF-SHA256 / AES-256-GCM, info = "bridgey-account-wrap-v1" 0x00 || key ID, aad "", box key
plaintext= sections: tag u8 || u32 length || bytes.  1 list, 4 lock (JSON), 2 settings (JSON), 3 own (JSON), 0 zeros up to a multiple of 4,096
```

**Lock**: which box key is in force. `{"by":"<member>","key":"<key ID>","sig":"<signature>"}`, signed by the identity key over `"bridgey-account-lock-v1" 0x00 || root ID || by || out || key ID`, with
`out = SHA-256("bridgey-account-out-v1" 0x00 || root ID || the members that are off, ascending)`.

- It holds only while `by` is listed and exactly those devices are off. As soon as another one comes off it stops holding by itself, and a listed device makes a new box key and signs a new lock. So after any removal, or two at
  once, the key in force is one that no removed device was given.
- Of two that hold, every device takes the one with the lower key ID, then the lower `by`. The lock is not part of the list and cannot fill it.
- One wrap for each listed device and one for the recovery key. A waiting or `device` device has none.
- At most 65,536 bytes. If it does not fit, `own` data is left out, oldest first. `status.full`: a list over 40,000 bytes does not go into the box, which only a listed device doing harm can bring about; removing it ends that.
- The reader takes the box only if the list inside is valid, belongs to its own list, and the lock inside holds for that list and names this key. Settings and own data are read only if the lock also holds for the list as this device knows it: a removed device could have written an
  older one.
- An unknown section is kept and written back.

Each device makes 32 random bytes, its **seed**, when it starts or joins. Seal key: HPKE DeriveKeyPair of `HKDF(seed, salt "bridgey-account-device-v1", info "seal", 32)`.
Write key: Ed25519 from the seed `HKDF(..., info "write", 32)`. Neither is the identity key, so the service never sees that one.

**Settings**: a JSON object, key to signed record. The same in the box and in `account.list`.

```
{"files.folder_conflict": {"v":1, "value":"merge", "changedAt":1800000000000, "version":3, "by":"<member>", "sig":"<signature>"}}

signed = "bridgey-account-setting-v1" 0x00 || list ID (32) || by (32) || changedAt u64 || version u64
         || u8 length || key || value: 0x00 false, 0x01 true, 0x02 || u8 length || text
```

- `by` is the changing device's member, `sig` its identity key over `signed` (as for an entry, base64url). About 230 bytes a record.
- **Rule: a record counts only while `by` is listed.** A membership that came off never is again. So a signer that is listed now
  was listed when it signed, and nothing depends on a time the signer wrote.
- **So a removed device's settings all stop counting, also the honest ones from before**, because nobody can tell those from ones it backdates. What must survive is signed again: whoever signs the new lock (the device that signs a `remove`, or for a
  device that left by itself the first that hears of it) signs again, with the same value and `changedAt` and `version` one higher, each record it holds by a device that is off. After the list was started again, the device that did it does so for those that are not on it any more.
  Nobody else signs another device's value again: a device that had not heard of the removal could otherwise pass on a value made by the thief.
- Until the new signatures arrive, a device keeps the value it has. A record that stops counting never changes a setting by itself; only a record that counts does.
- What this loses: a change the removed device made that the remover never received. The setting goes back to the last value the remover had.
- Winner between two that count: later `changedAt`, then higher `version`, then the larger `by`. More than a year ahead of this clock is dropped.
- Known keys take only their own values. An unknown key is kept and passed on if it is 1 to 64 of `a-z 0-9 . _` and its value is a boolean or 1 to 64 of `a-z 0-9 _` starting with a letter. At most 64 records.
- A `v` this build does not know: the record is kept and passed on while `by` is listed, not applied, and never wins here. At most 16 of these.

**Own**: per device, at most 4,096 bytes, signed by that device over
`"bridgey-account-own-v1" 0x00 || member || changedAt u64 || JSON`. Only these fields:

```
{"name": "...", "switches": {"<device ID>": {"<feature key>": true}}, "apps": {"<package name>": false}, "keeps": {"<setting key>": "merge"}}
```

`keeps` holds only the settings this device keeps different from the shared value, checked like a setting's value. Receivers show it and never apply it.

### Recovery key

- 16 random bytes, then 12 bits of check: 140 bits as 28 characters of Crockford base32, shown as seven groups of four: `XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX`.
- Check: the first 12 bits of `SHA-256("bridgey-recovery-check-v1" 0x00 || the 16 bytes)`.
- Reading: any case; spaces and hyphens ignored; `O` is 0, `I` and `L` are 1; `U` is refused. Errors: `length`, `characters`, `check`.
- `HKDF-SHA256(16 bytes, salt "bridgey-recovery-v1", info "sign" | "seal" | "write", 32)`: Ed25519 seed, HPKE DeriveKeyPair input, Ed25519 seed (the service's recovery writer).
- No slow hash: 128 random bits cannot be guessed, unlike a password.
- The core answers it as `recoveryKey` and keeps it, where the identity key is kept, until `recovery.saved`. The app checks the last four itself.

### Flows, message by message

All `account.*` messages are encrypted session messages behind `account_draft1`, at most 45,056 bytes of JSON, `version: 1`, base64url without padding. A device shows the key only
while it is on a list, joining or waiting, and never to a server or guest.

| Kind | From, to | Plaintext |
| --- | --- | --- |
| `account.invite` | a listed device to one already paired | `{version, via, again?, list?}`. `again`: to a device of the list the sender has just left behind, `list` the ID of the new one. After a No that list is not asked about again, and no other by the same device for a day |
| `account.join` | the device that wants to join | `{version, via, platform, seal, write}` |
| `account.joined` | the approver to it | `{version, scope: "all", "device" or "none", waiting?, helpers?: [{deviceId, key}]}` |
| `account.list` | listed devices, both ways | `{version, list, state, me, lock, key, data, entries?, part?, answer?, settings?, own?, all?}`. `entries` is the whole list, or with `part` `[n, of]` a piece of it (30,000 bytes each, in order); `me` the sender's own member; `lock` the lock it goes by or null; `key` the key ID it holds or null; `data` a digest of settings and own; `all` is true on the last message that brings all of them |
| `account.key` | a listed device to another | `{version, key}` |

**First device.** `start` with `via`. With an account: show `recoveryKey`, `recovery.saved`, then `box.write` and the service's `PUT` with `previous: null`.

**A new device N and a listed device L.**

1. N: `join.start`. Then the two pair as today, on the same network, over Tailscale, or by an invite `v: 2` when an account introduces them: N makes an invite with an
   **empty name**, `request.make`, and `POST /v1/approvals`. (An invite cannot name an iPhone yet, so an iPhone joins on the same network or over Tailscale.)
   - **Nothing is pushed.** N's screen asks the person to open Bridgey on a device they have, and polls its request every 3 seconds.
   - L looks for a request (`GET /v1/approvals`) when Bridgey opens, when it reconnects to the network, and every 5 minutes while it runs. The library says when with the event `look`; Android and the Mac time it themselves.
     Then `request.read`, and the approve screen before anything else. Yes there takes the invite and answers the service with `reply` `{"v":1}` (base64url); Not me declines.
   - The invite lasts 10 minutes, less than the service's 15 minutes. At its `expiresAt` N deletes the request and shows "expired" with one button to ask again.
   - On the Tailscale way the service plays no part. While it is on such a list, a computer looks every minute for the person's own devices that run Bridgey and are not paired, and shows what it finds.
     The person picks one: nothing is dialled by itself.
2. Six digits on both screens, yes on both.
3. N: `join.paired` with L's ID and key. The answer has `account.join` to send. From now on N listens to L only.
4. L: `receive`. `news` has `join_request`. L's person chooses the scope with the code; after the screen lock: `approve`.
5. **All my devices:** L signs the `add` (a computer on the Tailscale way signs the `check` too, when its own Tailscale named N on this connection). `send` has `account.list`, `account.key` and
   `account.joined` for N, and `account.list` for others.
   **Only this device:** nothing is signed. `send` has `account.joined` with `scope: "device"`.
6. N: `receive` each. It takes the list only from L, and only if both L and N are on it. `news` has `joined`.
7. With an account, L writes the box. Its `writers` come from the list, so N may write from then on.

**Waiting for a check.** `account.joined` has `waiting: true` and `helpers`, the computers that can check. N gets no list, no key and no names. Each computer looks for N on its own Tailscale every minute and
connects, or N does. The session is only for `account.*`: everything else is off. The computer asks its Tailscale who is there, sends `vouched`, and hands over list, key and `account.joined`.

**Joined over the local network, still waiting.** That network says nothing about whose device it is. While a device waits, each listed computer asks its
Tailscale every minute for the person's own devices that are on, opens a short separate connection to each as a reconnect to the waiting device, and closes it once the key
is proved and Tailscale has answered. Afterwards the new device sends `account.join` again when the two next connect, and is handed the list.

Nothing announces that a device is joining. A computer lists the person's own unpaired devices by their Tailscale names, and the person picks one.

**A device already paired.** `account.invite` is the one message sent to, and taken by, a device that does not show `account_draft1`: older versions ignore it. The app offers each one when a list starts. L: `invite.paired`, sends `account.invite`. D shows the question, Not me and Add. Add: `invite.answer`, sends `account.join`. L signs the `add` without a second yes, since its
person chose D and compared a code before. Nothing is signed before D's yes. On the Tailscale way it still needs its check.

**Not me.** L sends `account.joined` with `scope: "none"` and N stops joining. A paired device that says no to an invitation sends the same to L, which does not ask again.
N gives up by itself 10 minutes after it began.

**Trust on all my devices.** `approve` again with `scope: "all"` for a `device` record. N has to be connected. No new code.

**Every connection between listed devices.** Each sends `connected` for the other: `account.list` without entries. Different `state`: each sends its entries. A device without the key in force is sent `account.key`.
Then settings and own data. Do this before other features start on that connection.

**Remove.** `remove`. If the device brought others, the answer is `brought` with `devices`: show them, ask which go too, and send `remove` again with `keep`. A device the remover itself stands on has `needed` and stays. `trust.removed` names whoever is off: forget
each and close its connection. Send the list to connected devices and **write the box at once**: until then the service still takes the removed device's word. Then offer "Sign out other devices".

**A removed device hears that it is off.** For 30 days it is in `trust.waiting` with `why: "removed"`: let it connect for `account.*` and nothing else, and never dial it. It is sent its own removal, or that of the device that brought it, and what shows who signed it; nobody else is named, and the
connection ends. What it sends is not read. It is let in again after an hour at the earliest.

**A new recovery key.** With `oldKey` the list is started again with everybody on it, under a new key. Nobody is asked, and the others show `restarted`. **Without the old key nobody can tell the owner from a thief**, so this device starts a list of its own (new list ID) and sends each other device
`account.invite` with `again`. Each asks its person ("Study Mac started your devices again. Join?"); a yes leaves the old list and joins the new one without a code. An account added to a list that began with Tailscale is the same case. The old box is another list's: sign its deletion before `recovery.new`, send that once the new key is saved, then make a first box.

**Restore with the recovery key.** `GET /v1/box`, then `restore` without `accept`: show `devices` and `lastChange`. After a yes, `restore` with `accept: true` and `PUT` the `write` in the answer. On any failure throw the answer away, state included, and start with a
new `GET`.

**Start again after a theft.** `restore` with `keep`: the `entry` of each device that comes along, also ones that were taken off (`removed` in the answer without `accept`). They are listed at once and need no yes and no code. `keep: []` or `clean: true`: this device alone. Without `box` it starts from what this device holds,
or held until it came off at most 30 days ago. The one before may be in the service's older versions.

**After that**, a device that was kept goes on; one that had been taken off comes back by itself, from a kept device it meets or from the box (`joined` with `again`). Every other device goes to `reset`: it drops the records the old list made, keeps the ones a code made, and joins again like a new device. So someone holding
a stolen recovery key can cut devices off with it, but starting again never makes a device trust a new one that the key did not name. **Whoever has the key and the sign-in can name their own device**, though, and yours then trust it: every device shows `restarted` and `added`.

**The service's recovery writer** changes only in a write signed by the one before. The device that made the new recovery key keeps what it needs for that until `box.wrote`; until then `status.write` is false on the others.

**When the box is gone or somebody else's.** Whoever steals a listed device can delete the box and make another. So on `box_lost` (`no_box` comes from the app: op `box.none`), and each time the app opens while that has not been settled: `GET /v1/box/deleted`, then `box.deleted` with the answer.
With `found`, ask: "Your Bridgey box was deleted on 3 January. Put it back?" with the devices in it. **Never by itself, and never make a new box instead.** Yes: ask for the sign-in again if the service says `sign_in_again`, send `call`, read the box, and show the device list so that the person can remove the
one that did it. No: `box.deleted` with `no`. Without `found`: after `no_box` offer to make a new one (`box.gone`), after the others say nothing. While a listed device is asking this one to a new list (`invited` with `again`), that may be why the box went: the answer then has `asked` `{deviceId, name}`. Show the question first and the offer under it. A stolen device can ask too, so the question never hides the offer.

**Leave.** `leave` signs a removal of this device when it can, which lets everything it brought stay, then forgets the list and box key. It stays because the first phone usually added everything, and could otherwise not be given away. A thief with the phone and its PIN can use that, so the others show it: `removed` with `left` and `brought`, and `adderLeft` on each. Direct pairings stay.

### What a device does with the list

1. For each device that was taken off: forget the pairing with that ID **and key**, whatever made it, and close the connection. Once: a
   person may pair it again for this device alone, and that pairing stays until something new takes the device off. After that it is only let in to hear that it is off.
   **One ID, one key.** An ID and its identity key are made together at first run and never part. A list can still name two, because a stolen device writes what it likes. An ID belongs to the key this device knows it with, because a person compared the code here or the two have been
   connected. Seen only on the list, it is the first device of the list, then whoever was seen here first, until that one is off. Where two are new at once, it is neither, and this device then leaves the box alone. Any other claim is not trusted, gets no box key, and is shown to the person. A device that finds another claim to its own ID on the list
   takes it off by itself. An approval of an ID that is there with another key is refused (`remove_first`).
2. For each listed device it does not know: a pairing pinned to the listed key, with the ordinary defaults, but `screen_draft1`,
   `screen_control_draft1`, `phone_control_draft1`, `remote_input_draft1`, `mac_actions_draft1` and unattended access off for it until the
   person turns them on here.
3. A device it is paired with already keeps its switches. If its pinned key is another one, nothing changes: a list never replaces a
   key a person confirmed.
4. What is shown of a device is the name it signs itself (`own`), else what this device first saw. Another `add` of a listed device changes nothing.
5. A pairing the list made goes when the device is no longer listed. One a code made stays, unless rule 1 names it.

### Who is there, over Tailscale

`rust/proto/src/tailnet.rs`, shared with the `bridgey` command. A listed computer asks its own Tailscale `status` and `whois` about
the address of a live connection whose other end has just proved the waiting device's key. It signs a `check` only when all of this holds: the
connection runs between two Tailscale addresses, the near one its own; the answer is about the far one; neither is shared or
tagged; both belong to the same user; and the system is the one the device says it is. No answer, a late one or an odd one refuses.

### Finding each other for the first time

Two listed devices that never met have no pair secret from `connect.setup`. They use
`HKDF-SHA256(X25519(own seal key, the other's seal key), salt "bridgey-account-pair-v1", info idLow 0x00 idHigh, 32)`. Neither the server nor
another listed device can work it out. It only finds the other device and seals the signalling: the session still checks both identity keys.

### Why these choices

| Choice | Reason |
| --- | --- |
| ECDSA P-256 for entries, by the identity key | It is the key a person confirmed with the code, and Android Keystore and the other stores already hold it |
| Ed25519 for the recovery key and the writers | Its key pair comes from 32 derived bytes, and ring, which checks updates with it, takes them |
| HPKE (RFC 9180) for wrapping the box key, from the `hpke` crate | A device that was away and a key on paper have to open a new box key without being there. ring has no Diffie-Hellman with a stored key; a standard with test vectors beats putting one together |
| AES-256-GCM and HKDF-SHA256 for the box | As for sessions and sealed signalling. The key ID in the authenticated header ties the box to one key |
| Fixed binary entries | One way to write each entry, so an ID is the same everywhere and nothing depends on a JSON writer |
| A set, with no word on what a signer had seen | Whoever steals a device chooses that word. A set reads the same in every order, and more entries by a removed device can only take devices off |
| Removals for good, and a new membership at each join | A removal that can be undone can be undone by a thief. One that comes back is somebody else, so nothing old speaks for it or against it |
| The recovery key signs the root it is named in | Its public half is on the list. Without its signature anybody listed could plant a list that seems to be its owner's |
| The lock beside the list, bound to who is off | A removal alone ends the old box key. Nothing has to be counted, and a thief cannot run a counter up |
| No slow hash for the recovery key | 128 random bits. A slow hash helps passwords, and no password opens anything here |

## Compatibility

Adding optional fields or message types is backward compatible. Changing field
meaning, authentication, or required behavior requires a new capability or
major version. JSON is a codec behind the envelope model; a future protobuf
codec must preserve IDs, types, correlation, and negotiated semantics.

Notification reads follow the phone's Notification forwarding switch and blocked-app list, and
exclude Bridgey's own, secret, quiet ongoing, group-summary and Android-redacted notifications.
## Draft: calls quiet media (`call_quiet_draft1`)

Optional, starts off, protocol 2 only. The same encrypted, sender-bound call-state snapshots
reach permitted directly connected paired apps over LAN or Connect anywhere; this draft does
not grant transitive trust or authorize agent/CLI devices to originate media effects.

The complete [call/media contract](call-media.md#wire-contract) defines `calls.quiet_state`
(2,048-byte strict plaintext, version/revision/opaque call ID set/uncertainty) and `calls.quiet_result`
(1,024 bytes, observed counts and fixed capability reasons). Both use the normal tagged
session envelope, `messageId` replay protection, encryption, both advertised feature maps
and the receiver's per-device permission. Caller names, numbers, notification/media text,
volume, payload origin and remote-supplied policy never travel in these messages.

Snapshots renew every 25 seconds while active or uncertain and expire after 75 seconds without
a valid renewal. Equal revisions renew only identical sets and uncertainty; older revisions are
ignored. An empty set confirms source call end only when uncertainty is false. A previously
advertised source lost without a verified end stays uncertain until fresh observation; missing
evidence and another call ending never authorize autoplay under that uncertainty.
Local effects aggregate all permitted active sources. Only the final confirmed end follows
the local restoration setting; expiry, session loss, disable or revoke releases owned sound
without automatically resuming playback. Already-paused/muted players and later manual
changes remain the person's own. Shared strict vectors: `protocol/test-vectors/call-media-v1.json`.

## Draft: Calls window (`dialer_draft1`)

Status: **Draft, edition only.** A Calls window on the Mac: a keypad, contact search on the phone,
the phone's recent calls and a SIM choice. Each contact can be called through the phone, or through
the phone's WhatsApp (voice or video) using the contact rows WhatsApp adds to Android's contacts.
Call audio stays on the phone or its earbuds: Android does not let an ordinary app capture call
audio, so the Mac only starts calls. Upstream peers never see any of it. The full contract is in
`protocol/messages.json` (`dialer.*`).

**Negotiation.** Optional, off by default, protocol 2 only, never for agent devices. The phone sets
`dialer_draft1` for a Mac while its Calls window switch is on and that Mac is allowed (Settings >
Calls, and the Mac's device page); the Mac sets it for a phone while its own Calls window switch is
on and that phone is allowed. `dialer.*` goes only to a peer whose latest map shows the key, and
each side checks its own switch and grant again before acting. Messages are encrypted like
`sms.*` (`messageId` in the replay window, `version: 1`); requests carry a `requestId` (UUID) that
the answer echoes.

**Permissions.** Asked on the phone only when the Calls window is turned on, each with its reason:
Phone (`CALL_PHONE` to start a call without a tap, `READ_PHONE_STATE` to list the SIMs), Contacts
(`READ_CONTACTS`, for search and WhatsApp) and Call history (`READ_CALL_LOG`, for recent calls).
Refusing one leaves the rest working: without `CALL_PHONE` each call waits for a tap on the phone,
without contacts the Mac dials numbers only, without call history the recent list stays empty. The
Play build declares neither contacts nor call history and reports them `unavailable`.

**Placing a call.** `dialer.call` is a remote action. The phone refuses it (`refused`, reason
`disabled`) unless this Mac is allowed, at most one every 3 seconds and 10 in 10 minutes per Mac
(`rate_limited`), and refuses emergency numbers (`emergency`). With `via: phone` the phone
normalises the number as `calls.request` does and, when `CALL_PHONE` is allowed and Ask on this
phone first is off, starts the call through `TelecomManager.placeCall`, on the chosen SIM's phone
account when `subId` names one that is active (`no_sim` otherwise); the phone's own call screen
opens. Otherwise it posts a notification that starts the call when tapped (`confirm`). With
`whatsapp_voice` or `whatsapp_video` the phone looks up `dataId` in `ContactsContract.Data` and opens
it only when its MIME type is WhatsApp's (or WhatsApp Business's) voice or video call type
(`not_found` otherwise), with `ACTION_VIEW` on that row, as Android's Contacts app does. Android
lets an app open a screen from the background only in a few cases, so when Bridgey is not in front
the phone posts a notification that opens the call when tapped (`confirm`). Every call started
from a Mac, by either route, is an entry in the phone's activity stream.

**Contacts and recent calls.** (Keeping them on the computer is a separate choice:
[contacts and call history on a computer](#draft-contacts-and-call-history-on-a-computer-contacts_sync_draft1-call_history_sync_draft1).)
`dialer.contacts` searches by name or number with the provider's own
filter and answers at most 20 contacts, each with up to 8 numbers and its WhatsApp rows (the row IDs
the Mac sends back in `dialer.call`, and the WhatsApp number). `dialer.recents` reads the newest
calls from `CallLog.Calls` (at most 50), with the type, time, duration and the SIM. Both are read
when the Mac asks; nothing is kept on the phone, and the Mac keeps results only in memory while the
window is open. Names and numbers are never logged on either side.

**On the Mac.** "Open in WhatsApp on this Mac" opens WhatsApp Desktop's chat for that number
(`whatsapp://send?phone=`) when an app on the Mac handles that scheme; the call is then started
there, and its audio is the Mac's. Nothing about it goes to the phone.

## Draft: contacts and call history on a computer (`contacts_sync_draft1`, `call_history_sync_draft1`)

Status: **Draft, edition only.** A computer keeps a copy of the phone's contacts, and of its newest calls, so names show and
search works while the phone is away. One way, from the phone: a computer never changes the phone's contacts or history,
and there is no message that could. Placing a call still needs the phone. The full contract is in `protocol/messages.json`
(`contacts.*`, `calllog.*`); shared vectors: `protocol/test-vectors/contacts-sync-v1.json`.

**Two choices.** Each key is its own switch, off by default at both ends, and each end also allows the other device by name.
A device sets a key only for a peer it allows, on a protocol 2 session. A phone never sets them for an agent device or for
another phone (a peer that shows `notification_app_off_draft1`); a computer never sets them for a computer or an agent
device. Each side checks its own switch again before it answers or keeps anything. Settings sync does not carry them. The
Play build declares neither `READ_CONTACTS` nor `READ_CALL_LOG`, does not offer the switches and never sets the keys.

**What is shared.** For a contact with a phone number: the name, up to 8 numbers with their labels, starred, and a small
photo. For a call: the number, the name the phone shows, the direction, the time, the length and, on a phone with two SIMs,
the SIM's label. Nothing else, and no contact without a number.

**Messages.** Encrypted like `sms.*` (`messageId` in the replay window, `version: 1`); requests carry a `requestId` (UUID)
that the answer echoes.

| Message | Direction | Meaning |
| --- | --- | --- |
| `contacts.status`, `calllog.status` | phone to computer | `access`: `on`, `off` or `unavailable`. Sent after each map that shows the key on both sides, and when the permission changes |
| `contacts.changed`, `calllog.changed` | phone to computer | something changed; at most one every 5 seconds |
| `contacts.sync` / `contacts.page` | computer asks, phone answers | contacts new or changed `since` a cursor, and the IDs that are gone (`removed`) |
| `contacts.photos` / `contacts.photos_result` | computer asks, phone answers | up to 8 photos, each a JPEG of at most 3,072 bytes and 96 by 96 pixels |
| `calllog.sync` / `calllog.page` | computer asks, phone answers | calls new or changed `since` a cursor, and on the last page the IDs still on the phone (`present`) |

**Paging and the cursor.** A page has at most 200 entries and 40 KiB of plaintext. `more: true` means ask again from the new
cursor now, so a first copy and a later sync are the same loop, and one that was interrupted goes on where it stopped. The
cursor is text the phone wrote and only the phone reads: 1 to 128 printable ASCII characters. When it means nothing to the
phone any more (another contacts database, a clock put back, more than 29 days or 500 deletions ago), the page says
`reset: true` with no entries, and the computer deletes its copy and starts without a cursor. A computer accepts one reset
per run.

**On the phone.** Contacts are read in the order Android last changed them (`CONTACT_LAST_UPDATED_TIMESTAMP`, then ID), and
deletions from Android's own list of deleted contacts, which it keeps for 30 days. The cursor also holds when Android
created the contacts database. Android has no list of deleted calls, so the last `calllog.page` carries `present`: the IDs of
the newest 1,000 calls as ascending `[first, last]` ranges. The computer deletes every call outside them. The phone keeps
nothing, and watches for changes only while a computer that keeps a copy is connected.

**Photos.** A contact's `photo` value changes when its picture does. After the names, the computer asks for the pictures it
does not have, one request at a time, starred contacts first.

**What a computer keeps.** Per phone, at most 10,000 contacts, 1,000 photos and the newest 1,000 calls, protected as that app
protects its text message cache: files with permissions 0600 on the Mac and Linux, DPAPI on Windows. A copy is deleted at
once when its switch or that phone's permission goes off on the computer, when the phone's map stops showing the key, when
`access` is not `on`, when the phone is forgotten, and from Reset.
The switch is the only delete control. Names that contacts lend to text conversations are not written with those
conversations.

**Limits.** At most 60 `contacts.*` requests and 60 `calllog.sync` requests in 10 seconds per computer; more are answered
with `rate_limited`, and the computer waits 10 seconds.

**Matching.** Two written numbers are the same when their last 10 digits are, or all their digits when there are fewer. Text
with anything but digits, spaces and `+-()./`, or with fewer than 3 or more than 20 digits, is not a number, so a sender name
is never looked up. A search finds a contact when every word typed starts a word of the name, or when at least two typed
digits are in one of its numbers. Names and numbers are never logged on either side.

## Activity-aware notification routing (edition draft)

`device_presence_draft1` and `notification_routing_draft1` are optional protocol-2 capabilities for trusted devices, never restricted agents. The Mac publishes encrypted `presence.state` only to a compatible phone while Share when I'm using this device is on (the phone share flow's presence; notification routing reuses it). A version-1 sample has an increasing per-session sequence, state `active`, `idle`, `locked` or `unknown`, and integer `idleSeconds` only for active/idle. Active is under 120 seconds, idle is 120 through 86400; locked/unknown omit the field. The sample is at most 512 bytes, has unique keys and no extra fields. The phone expires it after 20 seconds of its own monotonic time; replay cannot refresh that lease. No sender wall clock is used. Session replacement, disconnect, revocation and Forget invalidate old samples.

The phone chooses an eligible active Mac, then an explicitly preferred connected Mac, otherwise phone-only. `notifications.post` may include `presentation: "alert" | "quiet"` only when both parties advertised notification routing. Missing means the legacy alert behavior; malformed or unnegotiated presentation is rejected. Quiet suppresses all automatic presentation effects including call overlays/ringing and code banners/floats/autocopy, while preserving permitted history, code extraction/reporting and call/media state. The first alert destination is retained for reposts of a logical message. Optional eventId is exactly 64 lowercase hexadecimal SHA-256 characters, only with negotiated routing and never on a call. It distinguishes a new message in a reused conversation notification; new events choose the currently active/preferred Mac and can alert again. Message metadata is used where Android exposes it; content-only fallback cannot distinguish identical messages from reposts. Calls and non-message updates stay pinned until removal. Non-chosen legacy peers receive no notification because they cannot honor quiet. `calls.quiet_state` keeps its independent all-device permissions and lifecycle.

Full behavior, defaults and acceptance limits: [smart device routing](smart-device-routing.md).
