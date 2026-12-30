# Mesh pairing and codes without a Mac

Design record. Phases 1 and 2 are released (app 0.10 Beta 22 and CLI 0.2.0, 4 November 2026).
This includes server code detection, the phone's SMS cloud fallback and
pairing over the tailnet ([Phase 2](#phase-2-2026-11-04)). Invites `v: 2`, one-hop Update all
and settings sync without a phone are built ([Phase 3](#as-built-phase-3)); email for servers
is not. The phone reads codes itself since 1.2 ([The phone as a reader](#the-phone-as-a-reader-12)). The design and
baseline below also describe future work. See [phase 1 as built](#as-built-phase-1-2026-11-04).

The problem: with every Mac asleep or away, nothing found codes and some devices could not pair. The aim is that any
device can pair with any other and none is central. Two changes:

1. **Peer pairing.** Any two Bridgey devices can pair: phone and Mac, Mac and Mac, Mac and server, server and
   server, phone and server. Each pair has its own trust, grants and audit. No device is the hub.
2. **Codes without a Mac.** Finding one-time codes no longer depends on a Mac being awake. The code reader (the
   guard, the prompt and the llama.cpp model runner) moves into the shared Rust core, so any device with the model
   can read codes: a server with the `bridgey` command now, the phone itself next.

## 1. Before phase 1

| Topic | Today | Source |
| --- | --- | --- |
| Pairing | Protocol 2 (commit and reveal, `bridgey-sas-v2` code, envelope tags). Phone and Mac on the local network; phone and server by invite (the server invites, the phone joins). A phone refuses an invite whose `p` is not `cli` | protocol.md "Pairing flow", "Remote pairing by invite" |
| Mac and Mac | **Works on the local network already.** A Mac lists every Bridgey it discovers, other Macs included, and since beta 19 two Macs that tap each other pair (the crossed pairing fix) | protocol.md |
| Server and server | A debug-only test hook (`bridgey pair --join`) | rust/cli |
| Hub | Settings sync relays through the phone; Update all from a phone reaches its Macs; agent grants, the codes broker and the agent audit live on the phone; Connect anywhere tunnels are per pair | protocol.md |
| Codes | Only the Mac finds codes (Swift CodeReader, CodeGuard, CodeText, EmailCodeRules, LlamaRunner; Gemma 3 270M fine-tuned, 253 MB GGUF). The phone gates mail previews and brokers codes the Macs send back (`codes.found`) to servers with Read codes | codes-from-email.md, agent-cli.md |

So with every Mac asleep, nothing new is found, and `bridgey codes --wait` on a server waits in vain.

## 2. One reader: `rust/codes`

The crate `bridgey-codes` is the code reader every device shares, ported line by line from the Mac's Swift:

| Part | Swift it replaces | Notes |
| --- | --- | --- |
| `text`: digit-box join, gate, links and copyright years blanked | CodeText.swift, `looksLikeOtpTraffic` | Lengths in UTF-16 units, as the Mac and Android count |
| `email`: pre-check and second-pass snippets | EmailCodeRules.swift | Passes all 477 vectors of `email-codes-v1.json` (written by the research's email_guard.py) |
| `guard` | `CodeGuard` (Swift and Kotlin) | Can only refuse |
| `prompt` | `CodeModelPrompt` | The trained prompt; only a string code counts |
| `service` | `codeServiceKey`, `codeSender` | The broker's key for a bare number is the sender lowercased |
| `candidate` | `codeCandidate` | Which notification is read and which text |
| `rules` | none | The reader that needs no model (1.2): a code only when the wording leaves no doubt, else "not sure" |
| `reader` | `CodeReader` | One budget for all passes; a mail gets up to two snippet passes |
| `engine` | `LocalCodeEngine` | Own thread, loads on first use, unloads after 15 idle minutes, `shutdown` before exit |
| `llama` (feature) | LlamaRunner.swift | Raw llama.cpp calls through `llama-cpp-sys-2` 0.1.161 (pinned): 512-token context, greedy, the model's chat template, stops when the JSON closes. Features `metal` (Apple GPU) and `android` (libc++ linked in) |
| `ffi` | none | One JSON call: C `bridgey_codes_call` for the Mac, JNI `RustCodes.nativeCall` for Android, the crate directly for the CLI |

**Single source of truth.** `rust/codes/examples/vectors.rs` writes `protocol/test-vectors/codes-reader-v1.json`
(guard, join, guard text, gate, service key, sender, prompt, parse, candidate, snippets). The Rust tests check the
file against the crate; the Android tests (`CodeReaderVectorsTest`) and the Mac tests check their copies against
the same file. A rule changes in Rust first; the vectors then fail every copy that differs, until phase 2 removes
the copies and the apps call the crate.

**Accuracy guard.** The production path of the crate, end to end (candidate rule, gate, join, model, guard, the
mail second pass), on the research's synthetic sets, same model file (`bridgey-otp-v1.gguf`, SHA-256 `69fe14b2...`):

| Set | Before (Mac, Swift, Metal) | Rust reader, Metal (M4 Mac) | Rust reader, CPU (x86-64 server, 4 threads) | Rust reader, Android arm64 (emulator, 4 threads) |
| --- | --- | --- | --- | --- |
| bench (42) | 30/30, 0 wrong, 0 false | 30/30, 0, 0 | 30/30, 0, 0 | 30/30, 0, 0 |
| synth (2,000) | 1,127/1,130, 0, 0 | 1,127/1,130, 0, 0 | 1,126/1,130, 0, 0 | not run (time) |
| hard2 (200) | 106/110, 0, 1 | 106/110, 0, 1 | 106/110, 0, 1 | 104/110, 1, 1 |
| hard3 (240) | 118/120, 0, 5 | 118/120, 0, 5 | 118/120, 0, 7 | 118/120, 0, 7 |
| hard4 (240) | 103/120, 5, 17 | 103/120, 5, 17 | 103/120, 5, 18 | not run (time) |
| mail blind (240) | 116/120, 0, 0 | 116/120, 0, 0 | 117/120, 0, 0 | not run (time) |
| mail blind2 (240) | 118/120, 0, 0 (116 with the rule frozen before it) | 118/120, 0, 0 | 118/120, 0, 0 | 118/120, 0, 0 |
| Median per message | 106 ms | 77 to 117 ms | 442 to 805 ms (shared, busy host) | 334 to 414 ms |

"wrong" is a wrong code on a code message, "false" a code shown for a no-code message. **On the same backend the Rust
reader gives exactly the Mac's numbers on every set.** CPU builds of llama.cpp differ from Metal by a hair, because
the arithmetic differs, not the code path: on x86, one code fewer on synth, two more expired codes in Indian languages
shown on hard3, one more on hard4, one more code found on mail blind; on arm64 (the phone's CPU), the same two on
hard3 and, on hard2, two codes fewer and one wrong code. The research's own CPU run gave 8 false on hard3. A busy host
also matters: with builds saturating the server, 7 of 2,000 reads took over 10 seconds, so a server reads with
a 20 second budget (the phone waits 30). The phone's own reader (phase 2) should be checked on the full sets on a
real device before it ships; the arm64 wrong code on hard2 is the one result that is worse in kind.

## 3. Codes without a Mac

### 3.1 Roles

- **Reads codes** (grant `codes`, unchanged): a server may ask the phone for codes (`codes.query`).
- **Detects codes** (new grant `codes_detect`, "Detect codes"): a device that has the model reads code messages
  the phone sends it and says which code it found. Macs detect implicitly (they get the notifications anyway).

The phone stays the place that grants, logs and brokers: one switch per device, one audit trail, one list of codes
(15 minutes, in memory, folded by service and code, newest first, Latest and Older), whoever found them.

### 3.2 Who detects

The phone decides per message:

| Order | Detector | When | What leaves the phone |
| --- | --- | --- | --- |
| 1 | The phone itself (1.2) | Always when codes are wanted here: the rules, then the model if it was downloaded | Nothing |
| 2 | A connected Mac reading codes for this phone (`sms_codes_draft1`, and this phone forwards it notifications) | Always, as today | The notification, as today |
| 3 | One connected server with Detect codes | Only when 1 could not read the message and 2 is not there, and only while some server has Read codes on | One code text message, to one device |
| 4 | The cloud | Only when 1 to 3 could not. On with Show codes on this phone, with its own switch | One text message that looks like it has a code, without links or long numbers, to Round Robin's relay and Cloudflare |

Options considered:

| Rule | For | Against |
| --- | --- | --- |
| **Fixed order, one detector (chosen)** | A code text goes to as few devices as possible; deterministic; no duplicates | A Mac that is awake but has no model reads nothing (rare: Codes from messages on means the model is there, or Cloud) |
| First available | Simple | Arbitrary; the server may see texts while a Mac is awake |
| Several, with dedupe | Most robust | Every code text goes to every detector: more exposure for no gain |

Every connected Mac that reads codes and gets this phone's notifications counts, with or without the agents mirror:
it sees the text anyway, so no server needs to. A Mac without the mirror sends nothing back, so servers get no code
while it is the only reader; that trades a little availability for less exposure. A Mac whose Notifications switch is
off on the phone receives nothing and does not count.

Among servers the one given Detect codes first wins (the grant's time on the phone, then the device ID). Device
IDs are random UUIDs each device chose for itself, so a "lowest ID wins" rule would let a paired server always pick
itself; the grant time is the phone's own record. At most 60 candidates an hour each (the slot is taken when the
server is picked, so two messages at once cannot both slip past), at most 20 waiting in all; a server that does not
answer within 30 seconds is not asked again for that message.

Detect codes is switched only on the phone: a Mac's `agents.grant_set` for it is refused (the phone answers with
`agents.state`, so the Mac's switch goes back) and the Mac shows the row read-only. It sends message text to a server,
so it needs a tap where the messages are. A Mac older than phase 1 skips the unknown grant and the
`codes.detect` activity rows (its decoder drops unknown grant keys and actions), so it neither shows nor changes them;
it keeps working for everything else.

### 3.3 One card, no duplicates

The broker already folds codes by service key and code, so a code found by a Mac and a server shows once, with
both ways in `via`. Each Mac keeps showing its own banner as today (its card logic folds the same code and service
within 10 minutes). Phase 3 sends codes found elsewhere to the Macs as `codes.found` the other way, so a Mac that
was away shows the same card without a second banner.

### 3.4 The phone as a reader (phase 2): measurements

The Rust reader built for Android arm64 (`cargo ndk`, static libc++, 6.1 MB binary), run on an Android 16
emulator (arm64, 4 vCPUs on an M4 Mac, 2.5 GB RAM), with the same model:

| Measure | Emulator | OnePlus 11 estimate | Basis of the estimate |
| --- | --- | --- | --- |
| Load and first read | 1.03 s | 1.5 to 2.5 s | Flash read of 253 MB plus the first run; once per 15 idle minutes |
| Per message, median / p95 | 357 ms / 477 ms | 0.5 to 1.0 s | Snapdragon 8 Gen 2 cores at roughly half to two thirds of an M4 core per thread for llama.cpp |
| Memory while loaded | 309 MB resident (peak) | the same | The model is memory mapped; unloaded after 15 idle minutes |
| Battery per message | not measurable on an emulator | 1 to 3 J (about 0.003% of a 5,000 mAh battery) | 3 to 4 W for under a second |
| Battery per day | | under 0.2% for 30 code messages, plus about 1 J per model load | |
| Storage | 253 MB | 253 MB | One download, Wi-Fi only |

That would be fast enough and cheap enough for a phone with 8 GB or more, with no message text leaving it. Real-device
numbers (thermal state, a cold flash read) were never taken. Phase 2 chose the cloud read below; 1.2 builds the
phone's reader on these numbers ([The phone as a reader](#the-phone-as-a-reader-12)).

### 3.5 Privacy

- A server sees a code text only if the phone's owner switched Detect codes on for it on the phone (never in a preset, its own
  window like every grant), only while no Mac reads codes, only while some server has Read codes on, and only text
  messages from the default SMS app that pass the gate (no other message ever leaves). Phase 1 sends no mail.
- One audit entry per message on the phone ("Read a code message", the app's name, never the text) and one on the
  server (`codes.detect`, phone, app, outcome; never the text or the code).
- The server keeps the text in memory for the read only; the model runs on its own thread; nothing is logged.
- The phone does not trust the server's answer: it takes one answer per message, only from the server it asked,
  within 30 seconds; it runs its own guard on the code against the text it sent; it names the service itself.

## 4. Peer pairing

### 4.1 Kinds of device

| Kind | `platform` | Pairs on the local network | Invites | Joins invites |
| --- | --- | --- | --- | --- |
| Phone | `android` | yes | phase 2 | yes |
| Mac (and later Windows, Linux apps) | `macos` | yes | phase 2 | phase 2 |
| Server (`bridgey`) | `cli` | no (no discovery) | yes | yes (phase 2 out of debug builds) |

Every pairing is the same protocol 2 first pairing: commitment, reveal, a six-digit code compared at both ends,
Allow pairing (or an open invite) on the receiving side, envelope tags. The joiner is side 0 and commits.

**Invites for every kind (invite `v: 2`).** Today an invite is `v: 1` and only a server invites (`p: "cli"`); the
phone and the `bridgey` join path refuse any other `p` (vectors `platform macos`, `platform android`, `no platform`),
and the phone stores every invite-paired device as `cli` (`AGENT_PLATFORM`), never with the invite's own field. A link
must never decide how far a device is trusted. Invites for other kinds are a new version with these rules:

1. **Its own keys.** A `v: 2` invite derives its rendezvous ID with `bridgey-invite-rdv-v2` and seals signalling
   with `bridgey-invite-signal-v2`, so a `v: 2` secret can never be used on the `v: 1` path. There is no fallback: a
   device that issued `v: 2` accepts only `v: 2`.
2. **The whole invite is bound.** Both ends hash the exact bytes the inviter sent: the inviter the fragment text it
   put in its own link, the joiner the text after `#` exactly as received, before any parsing, decoding or
   re-encoding. Both append `base64(SHA-256(fragment))` to the signed transcript, so a link edited in transit (another
   `p`, `n`, `c` or `x`) cannot complete. The JSON is refused if a key appears twice, if a key is unknown, or if `p`
   is not on the fixed list `android`, `macos`, `windows`, `linux`, `cli`. Refusing duplicate keys needs our own strict parser on each
   platform: `org.json`, `serde_json` and `JSONSerialization` all keep one of the values silently.
3. **The kind comes from the signed confirm.** `pairing.confirm` gains `platform`, inside the signed transcript
   (`... \0 initiatorPlatform \0 responderPlatform`), from the same fixed list. Each end stores the kind the other
   signed; `p` in the invite only chooses the words on the screen before the code, and a signed kind that differs
   from `p` fails the pairing. On the `v: 1` path any platform in the confirm is ignored and the peer is `cli`.
4. **Paired by link is its own fact.** Each end stores `pairedBy: "invite"` next to the platform, never folded into
   it. Defaults and inbound handlers check that flag: a device paired by link starts with nothing granted, a Mac
   included, and handlers that today trust "a Mac" (notifications to it, Update all starts, settings relays, Mac
   actions) treat it as an agent until the person switches things on. Its page carries a permanent "Paired by link" label.
5. **The code screen says what it is.** "Pair with Office Mac, a Mac paired by link? It can do nothing until you
   switch things on."

`v: 2` invites are refused by every build before this change (they check `v == 1`), so an older device can never
join one and treat it as a server invite.

### 4.2 What each pair can do

Each device decides and enforces what it lets a paired device do with its own things (its clipboard, files folder,
notifications, ring, codes), and logs it. Grants are per pair. Nothing is transitive: a device never acts for a
third device, except the two relays below, which carry only data that is safe to relay.

| Pair | Features |
| --- | --- |
| Phone and Mac | Everything today |
| Mac and Mac | Clipboard (sent by hand; automatic only with Handoff off, as today), files and folders, settings sync, Update all, Handoff takeover sync, Connect anywhere routes, code cards (phase 3). Not: notifications, texts, calls, screen, camera, phone files |
| Mac and server | The agent grants, decided on the Mac: notify and ask (a Mac notification with buttons), files (to Downloads/Bridgey/<server>), set clipboard, Read codes and Detect codes with the Mac as broker |
| Phone and server | Today's agent grants, plus Detect codes |
| Server and server | Files and notify only; no codes (a server is not a code source) |

### 4.3 Devices and permissions on a Mac

One list, three groups: **Phones**, **Macs**, **Servers**. A server paired with this Mac opens a page with "What this
server can do here" (the grants this Mac gives, the same rows and wording as the phone) and its Activity. Servers
paired only with a phone stay under "Servers paired with <phone>" (today's mirror), marked "Paired with <phone>". A server
paired with both shows once, with two sections.

### 4.4 Settings sync without a hub

Today a phone relays a winning change to its other peers. In a mesh every device may, with these rules:

1. **What crosses a device.** Every synced setting except `feature.remote_input`, `feature.mac_actions` and
   `feature.screen`, which are each device's own. The rule is the same for a snapshot and for a change. The first design let
   only four display and folder preferences cross; that left two computers that share only a phone out of step, so 1.2 went
   back to what 1.1 did, without the three that let one device see or control another
   ([folders-and-settings-sync.md 8.6](folders-and-settings-sync.md#86-between-all-of-a-persons-devices-12)).
2. **Stamps: a fixed rule at the device that made the change, none at relays.** Only the device where the person
   changed a setting stamps it: `changedAt` = the larger of its clock and the key's current `changedAt` plus one,
   `version` + 1, `changedBy` its own ID (the rule today). A relay never stamps, re-stamps or edits a record; it
   passes on exactly the record it stored. So a record has one stamp everywhere. A device whose clock runs ahead does
   not lock a setting: the next edit anywhere is stamped above it (current plus one) and wins. The only refusal is a
   fixed sanity ceiling, a `changedAt` more than one year ahead of the receiver's clock (a broken or hostile stamp);
   such a record is not stored or relayed by that receiver and is answered `settings.error` `invalid_message`. Nobody
   re-stamps in reply.
3. **Bounded memory.** Each device remembers, per key and per peer, only the stamp it last relayed, and per key, on disk, which
   device the record came from.
4. **Relay only winners, only to full peers.** A device that applies a record because it wins (higher `changedAt`,
   then `version`, then `changedBy`) sends it on to its other peers, never back to the one it came from; a record
   that does not win is not sent on. Devices paired by link, guests, servers and agents neither send relayed records nor receive them.
   Each device therefore sends each (key, stamp) at most once per peer, the flood stops by itself, and duplicates are
   no-ops. Because every copy of a record is identical and the winner rule is a total order, every device that receives
   a record ends on the same winner. The bounded exception: a record stamped more than a year ahead of some device's
   clock is refused by that device and by the part of the mesh it alone connects; the rest converge on it. The rate
   limit (20 in 10 seconds per peer) stays.
5. **`changedBy` only breaks ties.** It is a device ID the sender wrote; "Changed on <device>" names the
   authenticated device the record arrived from, never `changedBy`. Whether a record may go on is decided from that device
   too, also after a restart.

### 4.5 Update all without a hub

Update all reaches one hop past the device the person used, and only through peers allowed to pass it on:

- **A per-edge grant.** Each device has, per peer, "May start updates for my other devices" (off by default, never on
  for a device paired by link or an agent). A start with `forward: true` is accepted for passing on only from a peer
  that holds it here; from any other peer the start updates this device (as today) and goes no further.
- **One hop.** The device the person tapped (or whose own automatic run started) sends `updates.start` with a new
  `runId` (UUID) and `forward: true`. A receiver that accepts the forward sends the same `runId` once to its own
  connected peers with `forward: false`; a `forward: false` start is never passed on.
- **Rate limits per peer** stay (one start in 30 seconds, five an hour), counted for forwarded starts too.
- **Seen runs** are kept for 1 hour, at most 64; a `runId` seen before is answered `accepted` and not passed on.
- **What the screen says.** "Started by B" names the authenticated device the start came from. "From your phone, via
  B" is shown only if this device also received the same `runId` directly from the phone; otherwise it says "via B"
  and nothing more. If the direct copy arrives after the forwarded one (a seen `runId`, answered `accepted` and not
  passed on), the label changes to "From your phone, via B"; it never goes the other way. There is no `origin` field.

The device the person used installs itself last, as today. Older devices ignore the fields and do not pass starts on.
A start still names no version, URL or file, and each device installs only its own signed build, so none of this can
downgrade.

### 4.6 Routes

Each pair already has its own pair secret, rendezvous IDs and tunnels, so any two devices can connect anywhere. A
node registers at most 64 rendezvous IDs (three days per pair), enough for 21 peers. No routing through a third
Bridgey device; relays stay the relays.

### 4.7 Compatibility

Existing phone and Mac pairs, Mac and Mac pairs from beta 19, and phone and server pairs keep working unchanged.
New pair kinds need both ends to advertise `mesh_draft1` (phase 2); an older device refuses invites from new kinds as
today ("Update both apps to pair"). Nothing re-pairs.

## 5. Protocol changes

Phase 1 (built; contract tables and vectors updated):

| Item | Change |
| --- | --- |
| `codes_detect_draft1` | New draft key, appended last on both apps (`knownDraftFeatureKeys`, `KNOWN_DRAFT_FEATURE_KEYS`) and in the CLI. An agent sets it while it has the model runner and a model; the phone sets it for an agent while Detect codes is on |
| `codes.candidate` | Phone to agent, 4 KiB: `version` 1, `candidateId`, `source` (`sms`), `app` (`messages`), `sender` (at most 64), `text` (1 to 600 UTF-16 units, joined and gated), `postedAt` |
| `codes.detected` | Agent to phone, 512 B: `version` 1, `candidateId`, `outcome` (`found`, `none`, `failed`), `code` (4 to 12 letters or digits, with `found` only), `reason` (with `failed`) |
| Grant `codes_detect` | "Detect codes" / "Находить коды", detail "Reads your code messages when no other device is reading". Never in a preset |
| Audit action `codes.detect` | Phone: "Read a code message", detail the app's name. Server: outcome and app |
| `codes.result` `readers` | Now counts agents that can detect, as well as Macs |

Phase 3 (built, see [below](#as-built-phase-3)): `mesh_draft1`; invites `v: 2` (section 4.1: own derivation labels, the
fragment hash and the signed `platform` in the transcript, `pairedBy`); `updates.start` `runId` and `forward`
(section 4.5, no `origin`); the one-year stamp ceiling (section 4.4, no new message).

Designed, not built: `codes.found` from the phone to Macs under
`codes_cards_draft1`; `agent.*` served by a Mac; `codes.candidate` with `source: email` behind its own switch.

## 6. Migration

- Nothing changes for existing pairs. New keys are false until both ends know them.
- Detect codes is off for every server until the phone's owner switches it on.
- A server needs a build with the model runner (`--features detect`) and `bridgey codes model download
  --accept-terms` (the same file the Mac downloads, SHA-256 checked, Gemma terms accepted with a date).

## 7. Security analysis

| Threat | Before | After | Mitigation |
| --- | --- | --- | --- |
| More trust edges (mesh) | n phones times m Macs | up to n(n-1)/2 pairs | Each pair has its own keys, grants, audit and Forget; no transitive trust; a device acts only on its own things |
| A server is compromised | Agent grants only | Plus code texts while Detect codes is on | Explicit grant with a window; only when no Mac reads; one server per message; only gated SMS; text never stored or logged; audit on both sides; Forget revokes at once |
| A server injects codes | Not possible | Could claim a code for a message | One answer per candidate it was sent; the phone's guard must find the code in that text; the phone names the service; a refusal is logged on the server's activity |
| A server lies about a real token | | It could pick another code-like token in the text (an amount) | Limited to messages it was sent; the phone shows which server read what; a second detector cross-check is possible later |
| Replay | | | `messageId` in the replay window; `candidateId` single use; 30 second expiry |
| Flooding | | | 60 candidates an hour per server, 20 waiting; the server reads at most 4 at once and answers `busy` beyond |
| Relays in the mesh (settings, Update all) | Phone relays settings | Every device relays | Settings: remote control, Mac actions and screen sharing never cross a hop, in a snapshot or a change; where a record came from is stored; one stamp per record, set only where the change was made, relays never re-stamp, a one-year ceiling; no relays to or from link-paired devices or agents; bounded memory; only winners relayed; `changedBy` never shown. Update all: forwarding only from peers with the per-edge grant, one hop, per-peer rate limits, seen runs bounded, the authenticated sender shown; a start names nothing to install and cannot downgrade |
| A link decides trust (remote pairing for new kinds) | Server and phone only | Any pair | `v: 1`: only `p: cli`, stored as `cli`. `v: 2`: own derivation labels and no fallback, the received fragment hashed into the transcript, duplicate and unknown keys refused, the kind from the signed `pairing.confirm` (fixed list), `pairedBy: invite` kept apart and gating defaults and handlers, everything off, a permanent label; older builds refuse `v: 2` |
| A peer of a server claims to be a phone | | Another device sends `codes.candidate` | A release `bridgey` cannot join invites (debug builds only), so every peer of a release server is the device that joined its invite and passed the code check, which only the phone app does. A custom client that joins the invite is accepted as a phone; residual risk accepted until `v: 2` signs the kind |
| Device IDs gamed for priority | | A server picks a low ID to be asked first | Detectors are ordered by when they were granted, not by ID |
| A Mac switches Detect codes on | | | Refused on the phone; read-only on the Mac |
| The model file | | | The Mac and `bridgey` use only a manifest pinned in the build (file, size, SHA-256, name, terms), so release write access alone cannot swap the model or the terms; `bridgey` fetches no manifest at all; the Mac offers an online manifest only if it is pinned; `curl -q` ignores `~/.curlrc`; a refused resume starts again; SHA-256 checked before use |
| A message steers the model | | Text with `<end_of_turn>` or `<start_of_turn>` | The reader tokenizes the message without parsing special tokens (the template's own parts only); on the 3,646 eval prompts the tokens are identical to before. The Mac's Swift runner still parses them until it calls the crate (phase 2) |
| A server floods or stalls the reader | | | Slots held by a guard (freed on every path); a job whose caller stopped waiting is dropped; a prompt too long for the context is read on a shorter window without unloading the model |
| Candidates from a non-phone | | Another server sends `codes.candidate` | A server reads candidates only from a peer paired as a phone that has not sent `agent.hello` in the current session (the record resets with each session) |

## 8. Phases

| Phase | Contents |
| --- | --- |
| **1 (released)** | `rust/codes` as the single source of truth, its vectors, the accuracy guard; the server detects codes (`codes.candidate`, `codes.detected`, Detect codes, model download, audit); the phone forwards text messages to one server when no Mac reads; Android and Mac checked against the Rust vectors; phone feasibility measured |
| 2 (as first planned; [what shipped](#phase-2-2026-11-04)) | The phone reads codes itself (JNI to the crate, model download on Wi-Fi, a setting); the Mac calls the crate through `bridgey_codes_call` and drops its Swift copies; invites on every device (Mac shows and joins invites; `mesh_draft1`); a Mac grants servers |
| 3 ([what is built](#as-built-phase-3)) | Mac and Mac features in full (settings flood, Update all `runId`, code cards across devices); Devices and permissions in three groups; Windows and Linux apps on the same core |

## As built (phase 3)

Sections 4.1, 4.4 and 4.5 are built. The wire is in [protocol.md](protocol.md#invites-for-every-device).

| Part | Where |
| --- | --- |
| Links, keys, the signed transcript | `rust/proto/src/invite.rs`, for all five kinds of device; vectors `invite-v2.json` |
| The apps' way in | `invite.make` and `invite.read`, two commands of the core library that need no running node (`rust/core/src/invite.rs`) |
| Phone | `agents/MeshInvite.kt`, `PairingCoordinator.kt`, `ui/MeshInviteUi.kt` |
| Mac | `MeshInvites.swift`, `MeshInviteViews.swift`, `Pairing.swift` |
| Windows and Linux | `rust/client/src/invite.rs`, `bridgey_invite` in the C ABI, the pair page of each app |
| `bridgey` | `bridgey pair --any` makes one, `bridgey pair --join LINK` joins either version |
| Update all, one step further | `updates/MeshUpdates.kt`, `MeshUpdates.swift`; vectors `mesh-updates-v1.json` |
| Settings sync | One rule for snapshots and changes in `SettingsSync.kt`, `SettingsSync.swift` and `rust/client/src/settings_sync.rs`; vectors `settings-sync-1.2.json`; two computers new to sync agree which one asks |

Choices the design left open:

- **The kind is announced before it is signed.** Both ends sign both kinds, so each has to know the other's first.
  `platform` is therefore in the offer and the answer too, and the confirm must repeat it. Rule 5's words need it as well.
- **One strict reader.** The Rust code reads every link, so the apps have no parser of their own to keep in step.
- **Snapshots follow the same rule as changes.** The first build held only changes to it, so a snapshot could carry any
  setting on to a third device, and after a restart `changedBy` decided. The security review of 1.2 found it (M1).
- **Paired by link stays out of relays for good**, also after its features are turned on: it hears and sends changes
  directly, and updates directly, but nothing passes through it.
- **Windows and Linux** have no Update all yet. They take part in invites and settings sync.
- The control service is unchanged: an invite is one more rendezvous ID.

## Phase 2 (2026-11-04)

Phase 2 had the phone read codes **over cloud**, not with an on-device model; devices on the same
tailnet **pair with each other directly**; Detect codes defaults to **Until I turn it off**. One-hop Update all, Mac
invites (`v: 2`) and email for servers are deferred.

### Codes over cloud on the phone

When the phone could not read a text message itself, no Mac reads codes and no server with Detect codes is connected, it
asks Round Robin's relay ([services/otp-proxy](../services/otp-proxy/README.md), Cloudflare Workers AI, Llama 3.2 3B).
Released in phase 2 as an opt-in for servers; since 1.2 it is the normal way to read what the rules cannot.

- **The order: this phone, a Mac, then a server, then the cloud.** A Mac with Codes from messages reads on its own model
  and sees the text anyway. A server with Detect codes is one of the person's own machines, chosen for this job. The cloud
  is a third party (Cloudflare), so it comes last. It is asked only while someone wants the code: Show codes on this phone
  is on, or a connected server has Read codes. A message the rules or the downloaded model read, with or without a code,
  never goes there.
- **Its switch.** Settings > Notifications and calls > Codes from messages > **Use Cloudflare for codes**. It comes on with
  Show codes on this phone, right above it, and says what it sends. Turned off, it stays off. While codes on this phone are
  off it is off too, unless someone turned it on for their servers. Setup's codes question carries the same switch. Never
  synced; the Mac's choice between its model and the cloud is separate.
- **Existing installs.** At the first start of 1.2, someone who already had codes on (a server with Read codes, or codes on
  this phone in a beta) and never turned the cloud on gets "off" stored as their choice (`settleCloudCodes`, once).
- **Text messages only.** Only the text-message path (`AgentHub.smsCandidate`) calls the cloud; mail previews never do
  (a test pins the callers).
- **As little as possible.** Only a message with a number close to a word for a code (`cloudWorthy`, the check that hides
  codes in the notification history), which is stricter than the gate for the phone, Macs and servers. On the 900 hard
  messages, made to confuse it, it lets through 434 of 480 with a code and 147 of 420 without one; the looser gate lets
  through 480 and 348. Links, phone numbers and numbers of nine digits or more are taken out, also when they are written in
  groups ("4111 1111 1111 1111"), and the sender is not sent. A code right beside another number can go with it; then the
  cloud finds nothing. The Mac's cloud option takes the same out (`cloud_text`, pinned in the shared vectors).
- **The guard.** The relay's answer counts only if the strict guard finds the code verbatim in the text the phone sent.
  The phone names the service itself.
- **Limits and failures.** At most 20 cloud reads an hour from the phone, a 3 second timeout, no redirects. A failure,
  a time-out, a rate limit or a refused answer means nothing happens: the message's own notification is all there is.
- **Logged.** Each cloud read is one item in the phone's activity list ("Read a code message over cloud · Messages",
  with the outcome), never the text or the code.
- **What the relay keeps: nothing.** Its code never logs or stores a request, it has no storage binding and no AI Gateway,
  and request logs are off (`[observability] enabled = false`). Cloudflare says Workers AI keeps content only as long as
  the answer needs and does not train on it
  ([data usage](https://developers.cloudflare.com/workers-ai/platform/data-usage/)). The phone sends a random install id
  (`X-Bridgey-Install`, new every 30 days), used only as the rate-limit key.
- **How much it can take.** 10 calls a minute per install, 10 per address and 30 in all, per Cloudflare location. The
  account is on Workers Free: 10,000 neurons a day, reset at 00:00 UTC, after which calls fail instead of billing. At
  Cloudflare's rates for this model (4,625 neurons per million tokens in, 30,475 out) a message of about 200 tokens in and
  15 out costs about 1.4 neurons, so the day holds roughly 5,000 to 7,000 messages, for every phone and Mac together. This
  is an estimate from the published rates, not a measurement.

### Pairing over the tailnet

Devices on the same tailnet find and pair with each other without sharing a local network: Mac and Mac, server and Mac,
server and server, and the phone with Tailscale on.

The apps now guide setup through the separately installed official Tailscale app:
see [Tailscale setup](tailscale-setup.md). This is another connection method beside
Bridgey's own Connect anywhere service. No Tailscale engine, administrator API key
or new Bridgey account is added. The Mac can show Tailscale's read-only connection
state and discover Bridgey peers; Android exposes installation/open guidance and
the existing name/address entry, because the official Android client does not
publish its account state or peer list to other apps.

- **The pairing is the normal one.** The dialling side opens plain TCP to the other's tailnet address, port 42458, and
  makes a protocol 2 first pairing: committed offer, reveal, the six-digit code compared on both ends, the
  `bridgey-auth-v1` transcript, envelope tags. The receiving side answers only while it allows pairing (Allow pairing
  or its pairing screen on the apps; `bridgey pair --allow` on a server).
- **Finding devices.** The Mac reads `tailscale status --json` from the Tailscale app every minute (and on Look again),
  knocks on port 42458 at each online peer, and lists those that answer under Pair a new device as "On your tailnet";
  addresses already known for a trusted device are left out. `bridgey tailnet` lists the same. A tailnet name (MagicDNS)
  or address can be typed on all three (`bridgey pair --to NAME`). Discovery decides nothing: an entry has no device ID
  and no kind until the pairing authenticates.
- **Restricted until trusted.** A pairing made over a tailnet address with an identity key this device does not know
  yet (a first pairing, or a re-pairing under a device ID it already trusts, since the ID is the other device's own
  choice) starts restricted on the phone and the Mac, whatever the other device says it is: on the phone it is an agent with every grant off, on the Mac every feature reads
  off and only the session and `connect.*` are taken from it. Only the person lifts that, with **Trust as my device**
  (the device's page on the phone, Settings > Devices on the Mac); a device that advertises itself as a server is
  restricted again at its next features.update. Being on the tailnet grants nothing by itself, and a modified server
  that hides its kind gains nothing either. A pairing whose `bridgey pair` gave up (window over, cancelled) is never saved.
- **What a server gets: nothing.** The kind comes from the authenticated session, not from discovery or a link: a server
  advertises `agent_draft1`, `notify_draft1` and `ask_draft1` in its own map. The phone then stores it as an agent with
  every grant off, exactly like one paired by invite. A Mac keeps it in `agents.directDevices`: every feature reads off
  for it whatever the switches say, its features.update to it is empty apart from Connect anywhere, and anything it sends
  beyond the session and `connect.*` is dropped. Another server records it as `cli` and never takes code candidates from
  it (only from a phone paired by its own invite).
- **`bridgey pair --allow`** listens for at most 10 minutes (2 by default) on port 42458 (config `tcp_port`), bound only
  to this device's own tailnet addresses (loopback too in debug builds), takes connections only from Tailscale's ranges,
  at most three a minute from each source (checked as each is accepted; more than two waiting are closed), ends every
  attempt with the window, and pairs once. `tailscale status` is stopped after 5 seconds and never runs on the async
  threads. `bridgey pair --to`, the Mac's typed address (`[IPv6]:port` too) and the phone's typed name or IP refuse
  anything outside the tailnet (a name is looked up first and dialled only where it points into the tailnet), and a name two peers answer to
  dials neither. A phone paired with a server over the tailnet is restricted there too (`tailnet`, not `phone`), so it
  sends that server no code candidates: phones pair with servers by invite for Detect codes.
- **The cloud read** needs Show codes on this phone, or a server with Read codes that is connected now; its hourly limit is kept on disk (setting the
  clock back does not free it), the whole call has 3 seconds, at most 4 KiB of answer is read, and the install id is new
  every 30 days and after turning the opt-in off. Residual: a DNS lookup or socket call already blocking when the 3
  seconds end is not interrupted, so a read reported as failed may still reach the relay a moment later (the same text
  the person agreed to send).
- **After pairing** the two set a pair secret (`connect.setup`) and reconnect over Connect anywhere tunnels like any pair.

### Detect codes default

"How long?" for Detect codes lists "Until I turn it off" first; the other windows stay.

## The phone as a reader (1.2)

The phone reads the code messages it mirrors itself first; what it cannot read goes to a Mac, a server or
[Cloudflare](#codes-over-cloud-on-the-phone). Two things may want the
codes: **Show codes on this phone** (off until chosen, never synced) and any server with Read codes. While neither is
on, nothing is read here.

**What is read.** Text messages from the default SMS app, and mail from Gmail, Outlook, Proton Mail and Spark while Also
read codes in email is on: the same notifications, gates and previews as before (never a summary, a call or text Android
hid). It needs no SMS permission, so the Google Play build reads the same notifications and nothing more.

**Rules first** (`rust/codes/src/rules.rs`, no download). They answer only when one number is named as the code by a
fixed phrase ("OTP is 482913", "482913 is your Acme code", "Код: 482913"), no other unexplained number is left, and no
word says expired, used, wrong, promotion, delivery and the like. They know English and Russian; any other script, and
romanised Hindi or Urdu, is left to the model, because the words for "expired" are not known there. Codes with letters
are left to the model too. Measured with a Python prototype of the same patterns on synthetic messages:

| Set | Codes answered | Wrong code | Code shown for a no-code message |
| --- | --- | --- | --- |
| hard, hard2, hard3, hard4 (900) | 145 of 480 | 0 | 0 |
| generated (16,600) | 2,522 of 9,131 | 0 | 0 |
| mail previews (896) | 168 of 440 | 0 | 0 |

The patterns were tuned on the hard sets and on part of the generated ones, so those are not blind numbers.

**The model second** (Read codes on this phone, optional). For a message the rules are not certain about, the same model
file as the Mac (253 MB, pinned in the build with its SHA-256) through the same Rust reader, by JNI
(`libbridgey_codes.so`, loaded at the first code-like message):

- **Download:** once, after the Gemma terms are accepted, over Wi-Fi unless mobile data is allowed in the dialog. It
  resumes after a break or a restart, is checked before use, fetched once more if damaged, and can be cancelled or
  deleted. It is in no-backup storage; Reset > Everything deletes it.
- **Memory:** offered on phones with 4 GB or more (3.4 GB as Android reports it), and loaded only while Android is not
  low on memory and 500 MB are free above its low-memory line. The model takes about 310 MB while it reads.
- **One message at a time**, at most 8 seconds with loading. The model is freed after the last waiting message, so the
  next message loads it again (about 1 second on the emulator). A read past its time is dropped; the work already
  started ends by itself and then frees the memory.
- **A read that ends the app** twice in a row switches the model off until it is deleted and downloaded again, so one
  bad file cannot close Bridgey at every code.
- **The guard** runs in Rust and again in Kotlin: a code that is not in the message as written is refused.

The arm64 result of [section 3.4](#34-the-phone-as-a-reader-phase-2-measurements) stands: one wrong code in the 200
messages of hard2, which the guard cannot catch because the number is in the message. No real phone has been measured.

**The order** (`AgentHub.smsCandidate`). This phone; a connected Mac that reads codes, which gets the notification
anyway; one server with Detect codes, also when only this phone
wants the code; the cloud. The next one is asked only when the phone could not read the message
(no library, no model for an unsure message, too little memory, a failure). "Read, and there is no code" ends it, so
less text leaves the phone than before. Mail is read on the phone and by Macs only, never by a server or the cloud.

**What happens with a code.** With Show codes on this phone on, a silent notification "Code 482913 from Acme" with Copy
code, one for each service, for ten minutes; the lock screen shows no code, and the copy is marked sensitive, so
automatic clipboard and the clipboard history skip it. Servers with Read codes get it through the broker as before.
Computers get the notification and read it themselves as before, so no new message or feature key was needed;
`codes.result` `readers` now counts this phone too.

**Android 15 and later** hide code messages from Bridgey until the phone is linked to a nearby device. The phone cannot
read what is hidden, and does not try; Settings says so and offers the same link as before.

**Processors.** The model runner is built for arm64. x86_64 (emulators, a few Chromebooks) gets the rules alone unless the
build is made with `-Pbridgey.codesModel=all`.

## As built (phase 1, 2026-11-04)

Phase 1 answers "what if all Macs are offline" with a server that detects codes. Built:

| Part | Where |
| --- | --- |
| The shared reader, its vectors and the accuracy eval | `rust/codes` (`bridgey-codes`), `protocol/test-vectors/codes-reader-v1.json`, `examples/vectors.rs`, `examples/codes_eval.rs` |
| Swift and Kotlin held to the Rust vectors | `CodeReaderVectorsTests.swift`, `CodeReaderVectorsTest.kt` |
| Detect codes on the phone | `agents/CodeDetections.kt` (the rule, answer checks), `AgentHub.smsCandidate` and `codesDetected`, the grant and its words, `codes.result` `readers` |
| Detect codes on a server | `rust/cli/src/detect.rs`, `daemon.rs` (`on_candidate`), `bridgey codes model status|download|remove`, a `bridgey doctor` line, feature `detect` |
| Contract | `messages.json`, contract tables, `agent-v1.json` (`codesCandidate`, `codesDetected`), `protocol-v1.json` (draft list), wording table, en and ru strings |

**Live test** (an Android 16 emulator with a signed release APK; a separate `meshtest` profile of `bridgey` on a Linux
server, paired by invite and given Read codes and Detect codes for today):

1. **No Mac running.** `bridgey --profile meshtest codes --wait 2m --json` was waiting; `adb emu sms send 57575 "Your HDFC
   Bank OTP is 739204 ..."` was posted; the server read it 2 s later (with the first model load) and the
   wait returned `739204`, `readers: 1`. A second code, `G-551093`, came back as `551093` in about a second. A text
   without a code never left the phone. The phone's Activity for the server shows "Read a code message · Messages" and
   "Read the code from 57575"; the server's `bridgey audit` shows `codes.detect found` for each.
2. **A Mac too.** A throwaway Mac instance (own bundle ID, folder and port) paired with the emulator, Codes from messages on, the model warmed up. The next code (`640318`)
   was found by the Mac (`codes.found` sent once), the server received no candidate, and `bridgey codes` listed it once
   (`via ["sms"]`, `readers: 2`). No duplicate.

Found on the way: a Mac that has just been given its model outside the app reads the first code after the 2 second
budget (Metal compiles its shaders on the first run), so that code shows plain and, with that Mac counted as reading,
no server reads it either. The app warms the model up after its own download, so only test instances meet this.

**Not built in phase 1, and why:**

- The phone did not read codes itself: it was measured (section 3.4), not shipped, because the arm64 run gave one
  wrong code on hard2. It does since 1.2.
- No new pairing kinds: Mac and Mac pairing on the local network already works; remote pairing for Macs, Mac grants
  for servers and the mesh relays are phase 2 and 3 (sections 4 and 8). Phase 1's question needs none of them.
- The Mac and the phone do not call the Rust reader yet; their copies are held to it by the shared vectors.
- Servers get text messages only, not mail previews.
- The release tarballs (`scripts/rr/cli/build-cli.sh`, musl with zig) do not carry the detector; a server builds it
  with `--features detect` (agent-cli-setup.md section 6).
