# Shared session client (`rust/client`)

The Windows, iOS and Linux apps run the Bridgey session from one Rust library, `bridgey_core`: Windows and iOS
behind a C ABI ([`rust/client/include/bridgey_core.h`](../rust/client/include/bridgey_core.h)), Linux as a Rust crate
([`linux/`](../linux/README.md)). Android and the Mac keep their own Kotlin and Swift code.

## Where the session lives

| Part | Android (Kotlin) | Mac (Swift) | Rust before `rust/client` | `rust/client` |
| --- | --- | --- | --- | --- |
| Discovery (`_bridgey._tcp`, TXT `id`, `name`, `version`, `platform`) | `NsdDiscoveryService` | `BonjourDiscovery` | none (the CLI uses the tailnet only) | built-in DNS-SD (`mdns-sd`), or the host passes devices in |
| Frame codec (newline JSON, 65,536 bytes, depth 32, strict types) | `ProtocolDecoding.kt` | `ProtocolDecoding.swift` | `rust/cli/src/wire.rs` | the same code, moved here; the CLI re-exports it |
| Protocol 2 pairing (commit, answer, reveal, code, confirm, `bridgey-auth-v1` transcript) | `PairingCoordinator.kt`, `SessionSecurity.kt` | `Pairing.swift`, `SessionSecurity.swift` | CLI tailnet and invite pairing | yes, dial and answer, with Allow pairing, `not_armed` retries, three answered offers a minute, busy, and crossed pairing |
| Trust store and identity pins | identity in Android Keystore, trusted devices in private `bridgey.trust` preferences | `trust-v3.json` | CLI files | host storage callbacks (DPAPI on Windows, Keychain on iOS) or owner-only files |
| Encrypted session (AES-256-GCM payloads, envelope tags, 256-entry replay window, 16 bad frames close) | yes | yes | CLI | yes |
| Features (`features.update`, required keys, drafts read true only when JSON true) | yes | yes | CLI (agent map) | yes, with per-device switches stored with each trusted device |
| Heartbeat and reconnect (10 s ping, 30 s dead; 2, 5, 15, 30, 60 s for an hour, then 10 min; lower device ID keeps a crossed dial) | `Reconnect.kt` | `Reconnect.swift`, `SessionRegistry.swift` | tunnel heartbeat only | yes |
| Clipboard text (`clipboard.update`, `clipboard.rich` in, ack and rejected) | yes | yes | CLI | yes |
| Ping (`ping.v1`) | yes | yes | CLI | yes |
| Files (`files.v1`, JSON chunks of 24 KiB, both ways, one at a time per device or up to 4 with `files_parallel_draft1`, SHA-256 checked, never overwriting) | yes | yes | CLI (sending) | yes; received files go to a folder the host names, with names Windows accepts (`photo (1).jpg` on Windows, `photo 2.jpg` elsewhere) |
| Fast transfers (`files_fast_draft1`): binary frames of 256 KiB, their replay guard and the delay-based window | `FastTransfer.kt` | `FastTransfer.swift` | none | yes (`fast.rs`), checked against `files-fast-v1.json` |
| Resuming files (`files_resume_draft1`): an interrupted file continues after the receiver's verified 1 MiB blocks | `FileResume.kt` | `FileResume.swift` | none | yes (`resume.rs`), checked against `files-resume-v1.json`; see [file-resume.md](file-resume.md) |
| Battery (`battery.update`) and find device (`find.*`) | yes | yes | CLI | yes |
| Links (`quick.request` / `quick.result`, feature `links`, `open` to a Mac with `links_open_draft1`) | yes | yes | none | yes; a received link is an event, never opened by the library |
| Phone notifications (`notifications.post`, `remove`, `dismiss`, `action` with reply), quiet presentation (`notification_routing_draft1`) and presence (`device_presence_draft1`) | yes (phone side) | yes | none | yes, the desktop side: checked and bounded posts, quiet honoured, presence every ten seconds and on change |
| Codes from messages and email (`codes.*`, the code in a notification) | phone side | model or relay | `rust/codes` (candidate, gate, guard, model) | yes, with a rules reader instead of the model (`codes.rs`); the shared candidate rules and guard decide |
| The phone's media controls (`quick.request` media, `media.state`) and links the phone asks to open at once (`links_open_draft1`) | yes | yes | none | yes, the desktop side: Open links right away opens at most one link every 3 s per device; media commands go to the host and are answered once the player has acted; `media.state` on change and every ten seconds while playing |
| Connect away from home (`connect_draft1`: `connect.setup`, `connect.addresses`, tunnel sessions with `bridgey-auth-v2`) | yes | yes | CLI and the core | yes: the core's node runs in the client, pair secrets and learned addresses are kept with each trusted device, tunnels carry protocol 2 reconnects only |
| Self-update for direct downloads (the channel feed's `windows` and `linux` entries; size, SHA-256 and the release key's Ed25519 signature) | Play/APK updater | Sparkle | none | yes (`update.rs`: `check_platform` and `verify_file`, `bridgey_update_check` and `bridgey_update_verify` in the C ABI, no client needed) |
| Text messages (`sms_draft1`: conversations, sync, sends, MMS pictures, contacts, Mark as read, Block on phone) | phone side | yes | none | yes, the desktop side (`sms.rs`): the Mac's sync rules and cache, kept in the host's storage |
| The Calls window (`dialer_draft1`: status, contact search, recent calls, calls through the phone or its WhatsApp) and calls (`calls.request`) | phone side | yes | none | yes, the desktop side (`calls.rs`): the Mac's search, list and SIM rules; memory only |
| Contacts and call history kept on a computer (`contacts_sync_draft1`, `call_history_sync_draft1`) | phone side | yes | none | yes, the desktop side (`phonebook.rs`): the Mac's sync, cache and number rules; the caches are in the host's storage |
| Phone files (`files_browse_draft1`: places, folders, photos and recent documents, thumbnails) and folders from the phone (`folders_draft1` receiving, `into` downloads) and to it (`into` uploads) | phone side | yes | none | yes, the desktop side (`phone_files.rs`, `folders.rs`): files to the folder being browsed; both directions resume, also after a restart (`phone_files/journal.rs`) |
| The phone's screen and control of it (`screen_draft1`, `phone_control_draft1`: requests, the stream, frames, acknowledgements, control input on the shared contract) | phone side | yes | `rust/proto` contract only | yes, the viewer and controller side (`screen.rs`); frames go to the host through `bridgey_screen_frame`, never the event queue |
| A Mac's screen and control of it (`screen_control_draft1`, `display.*`: requests, the stream, frames, acknowledgements, control input on the shared contract) | viewer | source | `rust/proto` contract only | yes, the viewer and controller side (`display.rs`); frames go to the host through `bridgey_screen_frame`; this device says it is a viewer and controller, never a source or an input host |
| This device's own screen on another device (`screen_draft1` to a computer, `screen_control_draft1` to an Android phone) | source to computers, viewer of Macs | source to phones, viewer of phones | `rust/proto` contract | yes, the source side, view only (`share.rs`); the host captures and encodes. iOS uses it; Windows and Linux do not capture yet ([below](#not-covered-yet)) |
| What plays on a computer, shown and controlled from this device (`media`) | yes | yes | none | yes (`media.rs`), for a host with no player of its own to offer (`bridgey_set_media_viewer`); iOS uses it |
| Everything else (sending folders with a root, Update all) | yes | yes | none | not yet: each moves when a new platform needs it |

## How it works

- One `Client` per app. It listens on 42458, publishes and browses DNS-SD, and keeps one authenticated session per
  trusted device. All network work runs on the library's own two threads.
- The host drains one bounded event queue with `bridgey_next_event`, a blocking poll. When the queue is full,
  discovery and feature events make room first; anything else dropped is counted, and the host gets
  `EVENTS_DROPPED` and refreshes from `bridgey_snapshot`.
- Pairing: `bridgey_pair` dials (by discovered ID, address, or both). The other device shows a "wants to pair"
  prompt unless it allows pairing; this end tries again every 3 s for two minutes. Both ends show the same six
  digits, both people confirm, and only then is the device trusted, pinned to its identity key and protocol 2.
  `bridgey_allow_pairing` lets others pair with this device (call it while a pairing screen is open).
- Per-device switches: `bridgey_set_feature` with a device ID changes that device only; without one it changes
  the default. Connected devices get the new `features.update` at once.
- Files: `bridgey_send_file` hashes a file, offers it, and sends it once accepted; `FileProgress`, `FileDone` and
  `FileFailed` follow with the transfer ID (`bytes` and `total` are on the event). Received files need a folder
  (`receive_dir` in the config, or `bridgey_set_receive_dir`); without one, offers get `files.rejected`. A file is
  written to a hidden `.bridgey-<id>.part` beside it and only renamed once its hash matches. Files to one device are
  offered in the order sent, one at a time.
- With a peer that shows `files_parallel_draft1` (on by default; `Config::parallel_files`,
  `Client::set_parallel_files`, not in the C ABI yet) up to 4 single files are in progress at once, still offered in
  order, their chunks taking turns; files of a folder still go alone. Fast files share one window per device, and
  each may send one chunk when it has nothing unacknowledged. Cancelling or failing one leaves the others running. The
  receiver takes up to 4 single files from one device at once and answers a fifth with the outer `files.cancel`,
  its encrypted detail `{transferId, code: "busy"}`.
- Links: `bridgey_send_link` and the `Link` and `LinkSent` events.
- Hosts with their own Bonjour (iOS) build without the `mdns` feature and pass devices in with
  `bridgey_add_discovered` and `bridgey_remove_discovered`. A share extension sets `manual_connect` and calls
  `bridgey_connect` for the one device it sends to.
- Writes go through a queue, so reading never waits on the socket; file chunks wait when 16 are queued. Reads run in
  their own task and hand whole frames to the session, so a frame split across reads is never lost when a command,
  a chunk or the heartbeat wins a turn of the session loop; at most 48 MiB is read ahead.
- With a peer that shows `files_fast_draft1` (and `bridgey_set_fast_transfers` on, the default) chunks are binary
  frames of 256 KiB. The receiver acknowledges each one, and the sender keeps its unacknowledged bytes within a
  window that grows while acknowledgements come back quickly and shrinks when their round trip climbs 40 ms.
- With a peer that shows `files_resume_draft1` (on by default; `Config::file_resume`, `Client::set_file_resume`, not
  in the C ABI yet) an interrupted file over 1 MiB keeps its verified partial for 24 hours, its record in the host's
  storage under `file-resume`, and the next send of the same file continues after it. `FileProgress` then starts at
  the resume offset.
- A single file that was cut off goes on by itself (`sends.rs`, on by default; `Config::auto_resume`,
  `bridgey_set_auto_resume`), also after a restart, for 24 hours. Its `FileFailed` then says `waiting`, which is not an
  end: the same transfer ID continues, or ends with `expired`. `bridgey_retry_file` tries now, and cancelling the
  transfer also removes the partial on the other device. The list is in the host's storage under `send-resume`
  ([file-resume.md](file-resume.md#after-a-restart)).
- Battery and find device: `bridgey_set_battery`, `bridgey_find`, `bridgey_find_stopped`, and the `Battery`,
  `FindRequested` and `FindState` events.
- The phone's own features (`phone.rs`, one module per area) take JSON commands through
  `bridgey_phone(handle, area, device_id, command)`, which answers at once (`{"ok":true,...}` or
  `{"ok":false,"error":...}`), and report changes as one event kind per area (`name` says what changed, `text` holds
  JSON). The library keeps each area's state and talks to the phone; the host only shows it.
- Text messages (area 1, `sms.rs`) follows the Mac: without a cache, the phone's cursor is the starting point and the
  newest 30 conversations load; with one, `sms.sync` from the cursor on connect and after each `sms.changed`. At most
  200 conversations and the newest 200 messages of each are kept in the host's storage under `sms-<device>` (DPAPI on
  Windows), written at most once a second, and deleted when Text messages goes off at either end or the phone is
  forgotten (`keep` off stores nothing). Ops: `status`, `threads` (unread first; `filter: unread`), `refresh`,
  `older_threads`, `open`, `close`, `messages`, `older_messages`, `send` (to a conversation, a number or an SMS
  notification), `retry`, `discard`, `image`, `contacts`, `mark_read`, `mark_unread`, `block`, `forget`, `keep`.
  A send the phone never answered is `failed` with `unconfirmed` true: it may have gone out, so a host asks before `retry`.
  Events: `status`, `changed`, `send`, `image` (base64, kept in the host's memory only), `contacts`, `notice`,
  `reply_failed`. Notifications carry `smsReply` and `smsThreadId`, so a text's notification can be answered and
  opens its conversation.
- The Calls window (area 2, `calls.rs`) follows the Mac: the phone's `dialer.status` brings its recent calls; a search
  goes 120 ms after typing stops and an answer to an older one is dropped; one call at a time, at most one every 3 s;
  with two SIMs and nothing chosen, a call answers `choose_sim` so the host asks. A phone without the Calls window for
  this device but with `calls` on still takes a number as `calls.request` (answered outer-only with its own message
  ID). Never for agent devices; nothing is kept on disk. Ops: `state`, `recents`, `search`, `rows` (the list for what
  is typed: a typed number, contacts, then recent calls once per number), `call` (`address`, `subId`, `prefer` ask,
  sim1 or sim2), `whatsapp` (`dataId`, `video`). Events: `changed`, `call` (sent, started, confirm, refused with its
  reason, or no_answer).
- Contacts and call history (area 6, `phonebook.rs`) follows the Mac: when the phone says it may be read, and after each
  change, pages load from the last cursor until there are no more, then photos, eight at a time. At most 10,000 contacts,
  1,000 photos and the newest 1,000 calls per phone are kept in the host's storage under `contacts-<device>`,
  `contact-photos-<device>` and `calllog-<device>`. The host turns each key on per device, never as a default. Ops:
  `state`, `search`, `recents`, `name`, `photo`, `refresh`. Events: `changed`, `photos`. The other areas use it by
  themselves: conversations, recent calls and a notification title that is only a number carry the contact's name, and
  `rows` (area 2) and `contacts` (area 1) answer from the copy, with the phone away too. `kept` in the Calls `state` says
  which copies there are.
- Phone files (area 3, `phone_files.rs`) asks in two lanes with the phone's budgets (browse: 4 in flight and 40 per
  10 s; media: 4 active and 60 per 10 s), and each answer must start within 8 s. Ops: `status`, `places`, `list`
  (`placeId`, `path`, `cursor`, `sort`, `descending`), `media` (`media`, `files` or `recent`), `thumbnails` (up to 64
  `{key, ref}`, `replaces`), `cancel`, `download` (up to 100 refs, `folder` or the receive folder), `cancel_download`,
  `upload` (`placeId`, `path`, files), `send_folder` (`path`: a whole folder from this computer, no `into`, so the
  receiver's folder setting decides where it lands; folders to one device go one at a time, `queued` until then),
  `cancel_upload`. Events: `status`, `places`, `list`, `media`, `thumbnails` (one per
  batch, base64), `download` and `upload` (progress and outcome). A download is a folder transfer from the phone with
  `into`: the session's file engine writes each entry (binary frames or JSON chunks, verified against the manifest)
  under a name the folder receiver chose in that folder, and a clash becomes "name (1).ext"; nothing is merged or
  overwritten. A folder the phone sends on its own lands in the receive folder under its own (numbered) name. An
  upload offers the files with `into` to the folder being browsed, each name made portable. A folder that breaks off
  has the state `paused` and goes on by itself, inside its cut-off file, also after a restart; `already` says how many
  bytes were there. `retry_upload` tries now and `waiting` lists what is paused. The host advertises
  `folders_receive_draft1` with Files (a switch, so iOS sends nothing new).
- The phone's screen (area 4, `screen.rs`) follows the Mac's viewer: `request` asks (one open request per phone, at
  most every 3 s, 2 minutes to answer); the phone's `screen.status` arrives as `status` (with `needs`: `unlock`,
  `accessibility` or `android_11`); `started` carries the stream (its id is the frame source), size, `screenshots`
  (unattended access, about 3 a second: the window says Slower mode) and control. Stream messages keep their own
  sequence outside the shared messageId window, ended stream IDs (the last 1,024) stay refused, and 6 s without a frame
  or stats ends a stream. The host pulls each whole H.264 access unit (Annex B) with `bridgey_screen_frame`; taking one
  acknowledges it, at most 8 wait, and a host that falls behind loses them and gets the next key frame. Control:
  `control_begin` and `control_end`, the phone's states as `control` events, and `touch`, `scroll`, `navigate`, `text`,
  `key` and `press`, numbered as `screen.input` packets of the shared contract (`rust/proto/src/screen_control.rs`)
  with the session's connection nonce, `geometry_ack` first and after each `screen.geometry`, motion coalesced, within
  the phone's rates, a heartbeat every 2 s. Other ops: `status`, `stop`, `decoded`, `keyframe`. Events: `status`,
  `started`, `stats`, `geometry`, `control`, `stopped`.
- A Mac's screen (area 5, `display.rs`, `screen_control_draft1`) follows the phone's viewer of a Mac (Android's
  `DisplayViewerHub.kt`) with the same ops, events and JSON as area 4, so a host shows both in one view. `request`
  sends `display.request` with this device's capabilities: a viewer (H.264 decoding) and a controller (pointer, keys
  and text), never a source or an input host, since nothing may control an iPhone or iPad. The Mac's `display.status`
  arrives as `status` (`waiting`, `declined`, `busy`, `disabled`, `permission`, `locked`, `failed`, or `expired`
  here); `started` carries the stream, its size (the display's geometry), `displayName` and control (`capable` when the
  two devices' capabilities leave something to control with, `allowed` when the Mac said control may be asked for). A
  start that does not answer this device's open request is refused with `left_screen`, an invalid one with `invalid`;
  the last 16 ended stream IDs stay refused. Frames come through `bridgey_screen_frame` as a phone's do. Control:
  `control_begin` and `control_end`, then `pointer {x, y}` (coalesced), `button {button, down, x, y}` (`primary`,
  `secondary` or `middle`; transitions never dropped, a release always goes), `scroll`, `key`, `press` and `text`, as
  `display.input` packets of the shared contract with the session's connection nonce and the stream's counters from
  `display.start`; `touch` and `navigate` answer `unsupported`. `stop` takes a `reason`: `user` (the default),
  `left_screen` (the view closed or the app left the screen) or `screen_off`. Positions are fractions of the whole
  display once the host has taken off its letterbox (`display::letterbox`, the `letterbox` vectors).
- The screen keys say a role only together with who sends them: a Mac reads `screen_draft1` and
  `phone_control_draft1` from any device as "this phone shares its screen and may be controlled", and the phone reads
  `screen_control_draft1` from any device as "this Mac shows its screen". So a host turns `screen_control_draft1` on
  only for Macs and `screen_draft1` with `phone_control_draft1` only for phones (`bridgey_set_feature` per device, by
  the platform the device advertised), or a Mac would offer to show, or control, the host itself.
- This device's own screen (area 7, `share.rs`, event kind 38) is the source side of both screen lanes, view only. `role`
  says which one a device has: `phone` (`screen.*`, for a computer), `display` (`display.*`, for an Android phone) or `off`,
  the default, which leaves everything as it was for hosts that only watch. While a device has a role, that lane's messages
  from it are read as a viewer's. A request arrives as `request` and is answered `waiting` at once; the host then calls
  `start` with the encoded size, or `answer` with `declined`, `busy`, `disabled` or `failed` (and `locked` or `permission` for
  an Android phone). `start` without a request begins on its own to a computer, and answers `waiting: true` for an Android
  phone until that asks. `started` means the viewer is ready; the host sends whole H.264 access units with
  `bridgey_share_frame`, a key frame first and after every `keyframe` event, and follows `bitrate`. The library cuts frames
  into parts, paces them as the phone does, sends the statistics and ends the stream after 6 s without an acknowledgement.
  `geometry` announces a new size, `stop` takes `user`, `ended`, `locked`, `disabled` or `failed`. Other events: `stats`,
  `request_ended`, `stopped` (`reason` and `by`: `viewer` or `here`).
- What plays on a computer (area 8, `media.rs`, event kind 39): `state` carries the computer's `media.state` once checked,
  `cleared` says it is gone, `command` sends toggle, pause, next, previous, seek or volume and is answered by `result`. One
  command per computer is on its way at a time and four more wait. It needs `bridgey_set_media_viewer`: this device then
  never shows `media_peers_draft1`, sends no state and refuses commands.
- Settings that stay the same on a person's devices (area 9, `settings_sync.rs`, event kind 45) are about all devices at once, so
  the device ID is empty. The app calls `start` once with the settings it has and their defaults, `set` when the person changes some,
  and writes what `apply` brings. `state` gives each row's other values and the open questions; `apply_to_all`, `pin` and `answer` are
  the person's choices. The ops and events are at the top of the module. Rules: [folders-and-settings-sync.md 8.6](folders-and-settings-sync.md#86-between-all-of-a-persons-devices-12).
- `bridgey_hold` keeps a trusted device off: its session closes, this end stops dialling it and refuses a session it starts,
  until it is let go or paired again. It is kept in memory, so a host that keeps it across starts calls it right after
  `bridgey_client_new`. `bridgey_set_features_only` limits what a client offers to the keys given, whatever the switches
  say; iOS's broadcast extension offers one screen key.
- ABI 1 grows only at the end: `BridgeyConfig` fields after `data_dir` are read only when `struct_size` covers
  them, and new event kinds are skipped by hosts that don't know them.
- Three calls at the end of the C ABI are for tests only and never called by an app: `bridgey_set_lan_for_tests` (off, sessions
  come up only over a Connect away from home tunnel), `bridgey_simulate_phone_for_tests`
  (this client answers as a simulated phone and Mac, as the scripted peer's `--phone` and `--mac` do) and
  `bridgey_send_as_phone_for_tests` (what a phone sends: notifications, codes status, link and media requests), so a
  host's own tests can run real sessions where no peer process can be started (the iOS simulator).
- Guests: `bridgey_pair_confirm_guest` in place of `bridgey_pair_confirm` pairs for a while. The library enforces the limits
  and ends the link; the host shows `guest` from the snapshot (`secondsLeft`, `ending`, `own`, `acceptAll`), answers
  `GuestFile` with `bridgey_guest_answer`, and shows `GuestText` to read. Event kinds 40 to 44.
- Ownership: client handles are `uint64_t`, so a stopped or freed handle is refused rather than dereferenced.
  Strings in are borrowed for the call; strings and events out are freed by the library. Panics never cross.
- Media will not use the event path. File bytes never do: the library reads and writes the files itself.

## How it is checked

- `cargo test -p bridgey-client`: the shared vectors (`crypto-v1.properties`, including the protocol 2 code, and
  the golden frames in `protocol-v1.json`), feature-map rules against `protocol/messages.json`, and two clients on
  one machine that pair, exchange clipboard text both ways, wait for Allow pairing, refuse a wrong code, reconnect
  after a restart, refuse a changed identity, pair when both people start at once, and forget. The C ABI is tested
  the way a host calls it, including host storage callbacks.
- `tests/folder_resume.rs`: folders and single files that go on after a cut and a restart, a source that changed, a cancel
  while away, damaged resume data and a peer without the resume marks.
- `tests/files.rs`: files both ways, in order, up to 4 at once, refused, cancelled, changed after hashing; links; manual connect;
  devices the host finds and loses. `tests/files_fast.rs`: binary frames both ways next to JSON chunks, Windows
  names, cancels from either end, a dropped connection, two devices sending 24 MB to each other at once, battery
  and find device. `tests/files_resume.rs`: resuming after the sender or the receiver drops or restarts, and starting
  from zero when the source changed, the partial expired or was tampered with, a peer lacks the key, or on a cancel.
- Guests (`guest.rs`, [protocol.md](protocol.md#draft-guests-guest_draft1)): the allow list, clock, start check, limits and
  addresses against `guest-v1.json`. `tests/guest.rs` runs a guest link between two clients: a file that waits for its
  answer, text, everything else refused, Extend and End now.
- `protocol/test-vectors/session-client-files-v1.json` is a recorded session after pairing: battery both ways, find
  device, one file in binary frames and one in JSON chunks. `SessionClientFilesVectorTest.kt` and
  `SessionClientFilesVectorTests.swift` open every frame with the apps' own code (envelope tags, fast frame keys,
  AES-GCM, the file offer checks) and reassemble both files.
- `cargo test -p bridgey-cli`: the CLI's own session (which has paired with both apps since 0.10) pairs with the
  client in both directions.
- `protocol/test-vectors/session-client-v1.json` is a real session between two clients, recorded on the wire.
  `SessionClientVectorTest.kt` (Android) and `SessionClientVectorTests.swift` (Mac) check every frame with the
  apps' own decoder, commitment, code, proof, signature, envelope tag, AES-GCM and feature code.
- `protocol/test-vectors/session-client-notifications-v1.json` is a recorded session where one client sends what a
  phone sends (notifications, codes messages) and the Windows side answers (an action with a reply, dismiss, link
  request, advertising result, presence). `SessionClientNotificationsVectorTest.kt` reads every Windows message with
  the phone's own checks (64-character action tokens, presence decoding, codes payloads);
  `SessionClientNotificationsVectorTests.swift` decodes the posts' presentation as the Mac does.
- `session-client-quick-v1.json` records a phone's link and media requests and the Windows side's answers, its
  `media.state` and a link it sends. `SessionClientQuickVectorTest.kt` parses them with the phone's own code
  (`MacMediaState.parse`, `validatedWebLink`, `QuickRequestSequence`); `SessionClientQuickVectorTests.swift` checks the
  link with the Mac's. `cargo test -p bridgey-client --test connect` pairs two clients, lets them set up Connect away
  from home, cuts the local network and checks that the session comes back over a QUIC tunnel.
- The codes rules reader shows the right code for every sample in `otp-samples.json` that has one (30 of 30) and
  nothing for the 12 without.
- Text messages: every `sms*` group of `protocol-v1.json` (what the desktop reads from the phone, and the requests
  and sends it writes) is checked in `src/sms/tests.rs`, with the cache's merge, read and unread-first rules.
  `tests/sms.rs` runs a session against a client that answers as a phone (`simulate_phone_for_tests`, also the
  scripted peer's `--phone`): conversations, a send to delivered, a refused send, a picture, contacts, Mark as read,
  Block on phone, and the cache going when Text messages is turned off.
- The Calls window: every group of `dialer-v1.json` and the callsRequest group of `protocol-v1.json` are checked in
  `src/calls/tests.rs`, with the Mac's list and SIM rules. `tests/calls.rs` runs a session against a simulated phone:
  recent calls, a contact search, the SIM question, a call started, a WhatsApp call waiting for a tap, an emergency
  number refused, a call request when only `calls` is on, and an agent that never gets calls.
- Contacts and call history: every group of `contacts-sync-v1.json` is checked in `src/phonebook/tests.rs`.
  `tests/phonebook.rs` runs a session against a simulated phone: names, calls and search with the phone away, a switch off
  deleting only its own copy, and nothing kept until chosen.
- Phone files: every group of `browse-v1.json` (pages, download answers, thumbnails, previews and ranges read; media
  lists and cancels written), the `browseRef` group of `protocol-v1.json`, and `folders-v1.json` (portable names, paths,
  conflict names, case clashes, the manifest digest, a manifest's pages and the receiver's checks) are checked in
  `src/phone_files/tests.rs` and `src/folders.rs`. Names that need NFC composition are left to the host (Windows
  composes the names it uploads), so the vectors with combining marks are skipped. `tests/phone_files.rs` runs a session
  against a client that answers as a phone: places, folders, photos, thumbnails, the lanes under load, a download of a
  file and a folder tree that lands verified next to a file of the same name, and an upload of two files.
- The phone's screen: the `screen*` groups of `protocol-v1.json` (status, start, stats and stop as read here; started,
  ack and stop as written here; the frame header both ways), `phone-control-v1.json` (control objects, the phone's
  geometry and control messages, begin and end as written, negotiated input) and the connection nonce of
  `display-v1.json`, checked in `src/screen/tests.rs` with the frame assembler, the frame queue and the control
  sender's numbering, coalescing, rates, heartbeats and geometry rules. `tests/screen.rs` runs a stream from a
  simulated phone (a synthetic 96 by 160 H.264 clip in `tests/fixtures`, sent as unattended screenshots): frames pulled
  and acknowledged, stats, control with touch, text, keys and a rotation, Stop, Show phone screens turned off, and a
  disconnect. The Windows tests check the letterbox against `display-v1.json`.
- A Mac's screen: every group of `display-v1.json` this device reads or writes (status, start and the Mac's stream
  messages as read here; the request, started, ack, control and the viewer's stops as written here; frames, the
  connection nonce and the letterbox), checked in `src/display/tests.rs` with the control sender's pointer and button
  rules. `tests/display.rs` runs a stream from a simulated Mac (the same synthetic clip, Allow without asking): frames
  pulled and acknowledged, stats, control with a pointer, buttons, scrolling, text and keys bound to the session's
  nonce and the stream's counters, a display that changes size, Stop with its reasons, See Mac screens turned off here,
  the Mac taking its grant away, and a disconnect. `tests/ffi.rs` runs the same through the C ABI with the two
  tests-only calls.
- This device's own screen: `src/share/tests.rs` reads what it writes with the viewers' own decoders and checks the pacing and
  bit rate rules. `tests/share.rs` runs it against the shipped viewing side for both lanes: a request, frames, a turn, a
  refusal, Stop from either end and a disconnect, and also a device kept off, a limited session and a computer's player.
- `protocol/messages.json` lists `client` for the 138 kinds it speaks; a test fails if the sources and the list
  differ.

`include/bridgey_core.h` is generated: `BRIDGEY_WRITE_HEADER=1 cargo test -p bridgey-client --test header`. The
recorded session is regenerated with `BRIDGEY_WRITE_VECTORS=1 cargo test -p bridgey-client --lib vectors`.

## Invites

`Client::invite` (C: `bridgey_invite`, JSON in and out) pairs with a device that is somewhere else, by an invite `v: 2`
([protocol.md](protocol.md#invites-for-every-device)). It needs Connect away from home on, with a control service.

| `op` | Answer |
| --- | --- |
| `make` with an optional `name` | `id`, `link`, `qr` (rows of `0` and `1`, no quiet zone), `expiresAt` (Unix ms). It replaces an earlier invite |
| `accept` with `link` | `id`, `name`, `platform`: what the link says, for the screen before the code |
| `cancel` with `id` | The invite stops working at once |
| `usual` with `deviceId` | The device follows this one's usual switches from now on. Refused for a server |

An empty `name` leaves this device's name out of the link, as a link for `request.make` must.

A refusal is `{"ok":false,"error":...}`: `connect_off`, `invalid`, `version_1` (a server's invite, for a phone), `expired`,
`other_service`, `own`, `unknown` or `server`. `id` is the pairing ID that `PairingCode`, `PairingFinished`,
`bridgey_pair_confirm` and `bridgey_pair_cancel` use. The snapshot has `invite` (`id`, `joining`, `expiresAt`, `name`, `platform`,
`codeShown`, never the link), and each device has `pairedBy` and `usualFeatures`. Reasons that only an invite gives:
`invite_expired`, `invite_unreached`, `already_paired`, `invite_platform`.

Never log the link: it is the invite.

## Accounts

**Not in any build yet:** `ACCOUNTS_ENABLED` in `rr-edition.properties` is 0, so the apps and the shared code are built without it.
Every op then answers `unavailable`, and nothing is stored, asked or sent. `Config::accounts` turns it on for tests.

`Client::account` (C: `bridgey_phone` with area 10 and an empty device ID, JSON in and out) keeps the person's own list of
devices ([protocol.md](protocol.md#draft-accounts-and-continue-with-tailscale-account_draft1)). The library checks and signs the
list, keeps it in storage under `account`, makes the trusted devices match it, sends and answers `account.*`, and asks this
computer's Tailscale. The host does three things: the screen lock right before every op marked **lock** (then `"unlocked": true`),
the calls to the service that keeps the box, and the screens.

| Op | Fields | Answer |
| --- | --- | --- |
| `status` | | `status`, `trust` |
| `start` | `via` | `recoveryKey` with `via: "account"` |
| `recovery.check` | `recoveryKey` | `ok`, or `length`, `characters`, `check` |
| `recovery.saved` | | Only after the person typed the last four characters. Now the key is gone from this device, and a list started again asks the others (`send`) |
| `recovery.show` **lock** | | `recoveryKey` once more, until `recovery.saved`. After that `off` |
| `recovery.new` **lock** | `oldKey?` | `recoveryKey`. With `oldKey` the list goes on and nobody is asked. Without it, also as the step from Tailscale to an account, this device starts a new list and each other one is asked: `asked` has their IDs |
| `join.start`, `join.cancel` | `via` | |
| `approve` **lock** | `device`, `scope`, `vouched?`, `restricted` | `send`, `trust`, `waiting` |
| `decline` | `deviceId` | Not me |
| `restore.cancel` | | Forgets a restore whose box was not written |
| `invite.paired` **lock** | `device`, `restricted` | `send` |
| `invite.answer` | `device`, `yes` | `send` |
| `remove` **lock** | `deviceId`, or `entry` for one of `trust.doubles`; `keep?`: device IDs | `send`, `trust`. Without `keep`, when it brought others: `ok: false`, `error: "brought"`, `devices: [{deviceId, name, platform, addedAt, needed?}]`, and nothing has happened. Ask, then send the ones that stay as `keep`, or `[]`. `needed` ones stay anyway |
| `request.make` | `link` | `offer` for the service's `POST /v1/approvals`. Refuses a link that carries a name |
| `request.read` | `offer` | `link`, `platform`, `expiresAt`, or `invalid`, `expired` |
| `leave` | | `send` |
| `restore` **lock** with `accept` | `recoveryKey`, `box?`, `revision?`, `keep?`: `entry` values, `clean?`, `accept?` | `devices`, `removed`, `doubles`, `lastChange`; with `accept`: `write`, `trust`. `keep` or `clean` starts the list again with those devices or none, also ones from `removed`, and answers a new `recoveryKey`. They need no `box` on a device that is on the list or came off it in the last 30 days |
| `settings.put` | `values`: `{key: value}`, changed by the person here | `send`. The core sets time and version and signs |
| `settings.check` | `key`, `record` | `counts`, and `deviceId` and `name` of the signer |
| `pair.secret` | `deviceId` | `pairSecret` (standard base64) for a listed device: use it for Connect anywhere with a device that has no pair secret yet, so two listed devices that never met can find each other. Never log it |
| `signer` | `entry` | `listed`; with `true` also `deviceId`, `name`: that membership is on the list now |
| `own.put` | `data` | `send` |
| `data` | | `settings` (records that count, with `deviceId`), `own` by device ID; `pending: true` on a device that has just joined, until the others' settings have come: settings sync waits for them |
| `box.read` | the service's whole answer: `box`, `revision`, `writers`, `recoveryWriter` | `relation`, `rolledBack`, `write`, `trust`, `news`; or `earlier: true` and `call` for the box of the list this device left by starting again (`status.startedAgain`): send `call` to delete it |
| `box.write` | | `write`: `{body, writer, signature}` for the service's `PUT`, exactly as given |
| `box.wrote` | `revision` | |
| `box.call` | `method`, `path` (starts `/v1/`), `body?`, `recoveryKey?` | `writer`, `signature` (base64url) for a call only listed devices may make. `body` exactly as sent |
| `box.none` | | The service answered `no_box`: `lost: true` if there was one before, with `box_lost` |
| `box.deleted` | `boxes`: as `GET /v1/box/deleted` answers, `recoveryKey?`; or `no`: a revision | `found`: null, or `{revision, writtenAt, deletedAt, keptUntil, devices: [names], call: {method, path, body, writer, signature}}`, the newest that was this list's. With `asked` `{deviceId, name}` while a "Join?" is open. Ask the person, then send `call` as it is. `no` remembers that they said no |
| `box.gone` | | Only after the person said to make a new box where the service answers `no_box`: the next `box.write` has `previous: null` |
| `export` | | `copy`: readable JSON for Save a copy. No keys |

`approve`, `invite.paired` and `invite.answer` take a `deviceId`; the key, name and kind are what this device knows of it. `approve`
may come before the new device's request: it answers `queued: true`, waits two minutes and ends with the event `approved`.
`restore` with `accept` changes nothing until `box.wrote`, so a write that failed is just tried again. `{"op":"tailscale"}` looks for the
person's other devices on this computer's Tailscale and answers with the event of that name.

**When the box is gone or somebody else's.** Whoever steals a listed device can delete the box and make another. So on `box_lost` (`no_box` comes from the app: op `box.none`), and each time the app opens while that has not been settled: `GET /v1/box/deleted`, then `box.deleted` with the answer.
With `found`, ask: "Your Bridgey box was deleted on 3 January. Put it back?" with the devices in it. **Never by itself, and never make a new box instead.** Yes: ask for the sign-in again if the service says `sign_in_again`, send `call`, read the box, and show the device list so that the person can remove the
one that did it. No: `box.deleted` with `no`. Without `found`: after `no_box` offer to make a new one (`box.gone`), after the others say nothing. While a listed device is asking this one to a new list (`invited` with `again`), that may be why the box went: the answer then has `asked` `{deviceId, name}`. Show the question first and the offer under it. A stolen device can ask too, so the question never hides the offer.

Signing out of the account keeps the list: stop reading and writing the box, and call nothing here. `remove` takes another device
off and `leave` this one. A device that was removed can be paired again by code; that pairing stays, for this device alone.

After `remove`: `box.write` and `PUT` at once, then offer "Sign out other devices" (`POST /native/v1/sign-out`). `status.full` means that a device on the list has filled it: `write` waits until it is removed.
`status.recoveryNotice` is always null.

Events have the kind `Account` (55): `name` is the change, `text` its JSON.

| `name` | When |
| --- | --- |
| `status` | Any change; `text` is `status` |
| `join_request` | A device asks to join after pairing: `{deviceId, name, platform, via}`. Answer with `approve` |
| `invited` | An already paired device offers its list. Answer with `invite.answer`. With `again: true` a device of the present list started a new one: a yes leaves this list for it |
| `joined` | This device got its answer: `{scope, waiting, deviceId?}`, with the approver's ID for `device`. With `again: true` it had come off, and a list started again with the recovery key names it |
| `added`, `removed` | Any change of who is listed, made here or elsewhere: `{deviceId, name, entry, by, here}`. `removed` comes after the records it signs again are ready. `removed` has `left: true` and `brought: [{deviceId, name}]` when a device took itself off |
| `approved` | A queued `approve` ran: `{deviceId, scope, waiting, error?}` |
| `declined`, `expired` | Not me on the other device, or no answer in 10 minutes. The state is `off` again |
| `restarted` | A listed device started the list again with the recovery key, and this one is still on it: `{by}`. The recovery key is another one now |
| `reset`, `conflict` | See protocol.md |
| `same_id` | A second device claims the ID of one on the list: `{deviceId, name, entry, by, byName}`, once each. It is not trusted, and is in `trust.doubles` |
| `box_lost` | The box at the service is not this list's any more: `{why}`, one of `no_box`, `recovery_writer`, `writers` (somebody deleted it and made another), `not_listed`, `other_list`, `cannot_open` (that, or this device came off). Look for deleted boxes, see below |
| `write` | The box is out of date: `box.write`, then `PUT` |
| `not_checked` | This computer's Tailscale did not confirm a waiting device: `{deviceId, error}`. Shown only if the person is looking at that device |
| `key_differs` | The list has another key for a paired device; it needs pairing again: `{deviceId, name}` |
| `tailscale` | The answer to op `tailscale`, and whenever the minute's look found something else than before: `{state: running, not_running, not_installed or unknown, why, devices: [{name, platform, host, port, paired}]}`, the person's own devices that answer on Bridgey's port. `why` is null while it runs, else `not_installed`, `no_service`, `stopped`, `signed_out`, `not_approved` or `no_rights`. Pair with one by `bridgey_pair` and its `host` |
| `look` | Look for an approval request at the service now. Only with an account |
| `settings` | Records changed: `{keys}`. `data` has them |
| `own` | A device's own data changed: `{deviceId}` |

The library connects settings sync to the list by itself: the host sends `settings.put` for nothing, and `own.put` only for its
`name`, `switches` and `apps`. What the device keeps different (`keeps`) stays as settings sync has it.

In the snapshot each device has `accountScope`: `all`, `device` (trusted by this device alone) or null.

Never log a recovery key, a box, an answer to `pair.secret`, or what `write` holds.

## Not covered yet

- This device's own screen on the phone (`screen_control_draft1`, `display.*`), with Windows as the source. `share.rs` has the
  wire and the pacing, view only. It still needs Windows.Graphics.Capture for the display, a Media Foundation H.264 encoder (hardware where there is one) paced like
  the phone's, a `SendInput` host behind the contract's `HostSession`, and the Mac's grant model kept on the PC: a
  per-device Default, Off, Ask each time and Allow without asking in DPAPI-protected storage bound to the pinned key,
  the Unattended access switch (on by default), servers and agents always Off, an indicator naming the viewer with
  Stop that is always shown, and the raise guard while anything controls the PC. None of it can be tried without a
  Windows desktop, so Windows does not advertise the key.

- A live pairing with the shipping apps on real devices or an emulator; the checks above are on the wire format
  and shared code.
- Tailnet discovery (Tailscale's own addresses are learned through `connect.addresses`).
- Clipboard files.
- Link-local IPv6 addresses from DNS-SD are skipped (no scope ID is tracked).
