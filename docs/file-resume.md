# Resuming a file from its last verified chunk (`files_resume_draft1`)

Status: draft, November 2026 (roadmap v0.8). The wire rules are in
[protocol.md](protocol.md#draft-resuming-files-files_resume_draft1); the shared vectors are
`protocol/test-vectors/files-resume-v1.json` (written by `protocol/tools/resume_vectors.py`). Built in the session
client (`rust/client`, the engine Windows and iOS use), the Android app, the Mac app and the `bridgey` agent CLI
(on the session client's code), which all check the same vectors. Since 1.2 folders go on inside their cut-off file too, and what was being sent outlives a
restart of the sending app ([Folders](#folders), [After a restart](#after-a-restart)).

## What it does

A file interrupted by a disconnect, a timeout or either app quitting continues after the bytes the receiver already
holds, instead of from byte zero. A retry (by the person, or by an app that retries on reconnect) sends a normal offer
marked `resumable`; a receiver holding a verified partial of that content from that device answers `files.resume` with
its verified length and the SHA-256 of those bytes; the sender checks the hash against its own file and answers
`files.resume.ack` with that offset, or 0. Chunks follow from there and the whole file's SHA-256 is checked before the
file is saved, as for any file.

## Decisions and why

| Choice | Why | Cost |
| --- | --- | --- |
| A contiguous verified prefix, not a map of blocks | One offset covers every interruption a single stream can have; chunks, pacing and acknowledgements stay as they are, JSON or binary. | A gap in the middle cannot happen, so nothing is lost by this. |
| The receiver decides the offset | It is the only side that knows what is on its disk. The sender can accept the offset or start from zero, nothing else, so a sender cannot make a receiver write anywhere new. | None. |
| Content identity (device, size, SHA-256), with a fresh `transferId` per attempt | Transfer IDs keep their replay guards and ownership rules (a reused ID would collide with the binary-frame sequence guard and the ended list). The sender keeps no resume state, so a resume works after the sender restarts and on any platform that hashes before offering, which all three do. | Two sends of the same file from the same device share a partial; the result is the same file, so that is harmless. |
| Offsets in whole 1 MiB blocks | The sender keeps the hash at every 1 MiB while hashing the file for the offer, so it checks a prefix without reading the file again. On Android the source may be a cloud document provider, where a second read could cost as much as the transfer. | 32 bytes per MiB on the sender (320 KiB for a 10 GiB file, 8 MiB for 256 GiB with `files_large_draft1`); up to 1 MiB less than the receiver held is resent. Files of 1 MiB or less are never resumable. |
| The receiver reads its prefix again before every resume | Proves the bytes on disk are the ones recorded, whatever happened to them meanwhile. Portable, unlike saving a SHA-256 implementation's internal state, which no platform library supports. | Reading up to 10 GiB at disk speed (seconds on a desktop, under a minute on a phone), off the session's thread; the sender waits up to 120 seconds for the answer. |
| `files.resume.wait` every 30 seconds while the receiver reads | A read longer than the 120 seconds (10 GiB on a slow external disk or a network share) would otherwise end in the sender's timeout and `files.cancel`, and a cancel deletes the partial; the next attempt would time out the same way. Each wait starts the sender's 120 seconds again, so the sender waits exactly as long as the read lasts. Simpler than a cancel that sometimes keeps the partial, and it cannot loop. | One outer message every 30 seconds during a long read. A receiver whose read hangs keeps the sender waiting until someone cancels. |
| The sender checks the receiver's prefix hash | A receiver whose partial and record are both wrong (a bug, or something with write access to the app's storage) gets the whole file instead of a doomed tail and a failed check at the end. | Nothing: the hash is already kept. |
| Fall back inside the same transfer (`offset: 0`) | One round trip and no new transfer ID when the prefix does not match. | None. |
| The partial stays where it was written; only the record is private | Saving stays an atomic rename in the same folder, with no copy of up to 10 GiB and no second free-space check. The record, in the app's private storage, is what the receiver trusts, and it checks the partial against it before use. | A hidden part file can sit in the receive folder for up to a day. Its bytes are the file the person was being sent, so it exposes nothing the finished file would not. |
| 24 hours, 4 per device, 16 and 20 GiB in all | The folders journal's window. Bounded disk even with a misbehaving paired device. | A partial older than a day starts again from zero. The older engine proposal's seven days was not adopted. |
| Record every 64 MiB and on every clean end, only synced bytes | A crash loses at most 64 MiB; the sync cost is spread out. A record written as a resumable file starts lets the next start sweep partials a crash left behind. Acknowledgements stay flow control: acknowledging is not syncing. | A sync every 64 MiB on the receiver. |
| Cancel and forget delete; interruptions keep | A cancel is the person saying they do not want the file. | None. |
| Automatic retry in the session client too (1.2) | Every host needs the same rules and the same list on disk. `FileFailed` with `waiting` is not an end; the same transfer goes on. `auto_resume` off gives the host `interrupted`, as before. | A list and a journal in the host's storage. |
| The Android and Mac apps retry interrupted single files on reconnect, on by default | Folders already resume by themselves, and a file that resumes from its offset costs little to retry. Settings > Files, "Resume interrupted files automatically", turns it off. | An interrupted file the person no longer wants comes back on reconnect unless they cancel it or turn the setting off. |

## Security in one paragraph

Protocol 2 sessions only; both messages are encrypted and pass the replay window. The receiver finds a partial by the
authenticated device and the content the offer states, in its own receive folder: no path, name, size or transfer ID
from the peer selects it, and a device reaches only partials it sent itself. The receiver proves what it holds with a
hash the sender checks against its own file; the receiver in turn trusts nothing the sender says beyond what the final
whole-file SHA-256 confirms. Records only accept partial names the client generates (`.bridgey-<uuid>.part`), so a
damaged record cannot point a deletion elsewhere.

## In the session client

- `rust/client/src/resume.rs`: the record store (claim, save, release, sweep, forget and the limits), the running
  hash with block checkpoints, the sender's answer, and both payloads. Unit tests check every vector.
- `rust/client/src/session.rs`: `resumable` on offers, `files.resume` and `files.resume.ack`, re-reading a partial on
  a blocking task, checkpoints, keeping partials when a session ends.
- `rust/client/src/client.rs`: records in the host's `Storage` under `file-resume`, the sweep at start,
  `Config::file_resume` and `Client::set_file_resume` (on by default), forgetting a device drops its partials.
- `rust/client/tests/files_resume.rs`: resume after the sender drops and restarts, after the receiver drops, after the
  receiver restarts (JSON chunks), a whole file kept, the source changed, a tampered partial, an expired partial, a peer
  without the key, cancels and forgetting, a re-read longer than the answer window (the waits keep the sender
  waiting) and a sender that hears no wait (it gives up at its window and the cancel takes the partial).
- `rust/client/src/vectors.rs` records `protocol/test-vectors/session-client-resume-v1.json`, a reconnect that
  resumes (the resumable offer, `files.resume.wait`, `files.resume`, `files.resume.ack` and only the tail in binary
  frames). The Android and Mac suites open every frame with their own code.

## In the Android and Mac apps

Both apps run the same rules as the session client, identical on the wire; the reference is `rust/client`.

- **Advertising.** `files_resume_draft1` on protocol 2 sessions only, never to agent devices; its place in the known
  draft keys is right after `files_fast_draft1` on both.
- **Sender.** The hashing pass keeps the SHA-256 at every 1 MiB (Android: `RunningHash.of` over the content URI; Mac:
  `ResumeHasher` in `OutgoingFileTransfer.init`). Single files over 1 MiB to a device with the key are offered
  `resumable`. The wait for the answer is 120 seconds and starts again at each `files.resume.wait` (Android: the offer
  coroutine; Mac: the row the 120-second stall sweep watches, refreshed by each wait). The answer comes from the kept
  hashes; the source then skips to the offset (Android: `skip()`, read through when a provider cannot seek; Mac:
  `FileHandle.seek(toOffset:)`), and a source that cannot reach it starts from zero with `unreadable`.
- **Receiver, Android.** Single files are pending MediaStore entries in `Download/Bridgey`, now always opened `"rw"`;
  a kept one is reopened `"rw"` (never `"w"`), re-read through a read-only descriptor, cut to the recorded length with
  its file channel and written from there. A provider that cannot open `"rw"` gets `"w"` and nothing is kept there.
  Records are `noBackupFilesDir/file-resume.json`, written atomically, naming each entry by its URI. Once per process,
  before any file arrives, the sweep drops records that can no longer be resumed and deletes this app's pending
  entries directly in `Download/Bridgey` that no record names (folders write below it and keep their own). The free
  space check counts only what a kept partial still lacks, so a nearly full phone can still finish a file.
- **Receiver, Mac.** Single files are `name.bridgey-part` beside the name they reserve, opened with
  `FileHandle(forUpdating:)`; a kept one is reopened the same way, re-read, then `truncate(atOffset:)` and
  `seekToEnd()`. Records are `file-resume.json` in the Application Support folder (owner-only). The final name is
  chosen when the file is saved: the reserved one while it is free, else the next free one, never overwriting.
- **Both.** The partial is synced before a record names its bytes: at the start of a resumable file (nothing verified),
  every 64 MiB, and when it is kept. A disconnect, this end's own stall timeout or quitting keeps a resumable partial
  (`cancelTransfers` and the stall sweep now do); a cancel from either side, a failed check, an invalid answer or
  chunk, a changed source and forgetting the device delete it. The re-read runs off the session's thread, with
  `files.resume.wait` every 30 seconds, and it keeps the row alive so the stall sweep never ends a check. A resumable
  send that stops moving (no acknowledgement in time, or a failed write, while the session still looks alive) ends as
  interrupted without `files.cancel`, so the receiver keeps its partial and automatic retry picks the file up; seen in
  the live check, where a receiver killed over a Connect anywhere tunnel left the session up for another 50 seconds.
- **Resume interrupted files automatically** (Mac: Settings > Files, on by default; the phone always does it since
  27 December 2026, except where it was turned off before, until Files is turned on again. Android `files.auto_resume`, Mac
  `settings.files.autoResume`, on that device only, not synced). Single files a disconnect interrupted to a device that
  showed the key (the one in flight and the queued ones) go again, in their order, through the same path as Retry
  when that device reconnects with Files on within 24 hours. Off, they wait for Retry as before. The list is on disk
  since 1.2 ([After a restart](#after-a-restart)).
- **Tests.** Android: `FileResumeVectorTest` (every vector), `SessionClientResumeVectorTest` (the recorded resume,
  frame by frame) and `FileResumeSessionTest` (the real coordinator against a fake Mac over loopback and a fake
  MediaStore: both directions, drop and restart on either side, a whole file kept, mismatch and invalid answers,
  tampered, expired and orphaned partials, a changed source, a peer without the key, cancels, forgetting, the waits
  and automatic retry on and off). Mac: `FileResumeVectorTests`, `SessionClientResumeVectorTests` and
  `FileResumeMatrixTests` (the same matrix through the app's transfer classes, connected in process).

## Folders

The wire rules are in [protocol.md](protocol.md#resuming-inside-folders). There is no new feature key: a resumed offer
carries `resumable`, which a 1.1 sender never sets and a 1.1 receiver ignores.

| Choice | Why | Cost |
| --- | --- | --- |
| The manifest keeps its types, paths and order; only sizes and hashes of files that had not arrived may change | Indexes keep their meaning, so `completedBitmap`, `partial` and the journals need no translation. | Files added to the folder after it was sent are not part of it; removed ones fail as `unreadable`. |
| The receiver stores a digest of the layout, not the manifest | A few bytes instead of up to 4 MiB, and enough to refuse a folder that is not this one. | None: the sender sends the manifest again anyway. |
| The sender looks at every file that has not arrived before it offers again | A changed file goes whole under its new hash. Without this the folder ended as "changed" on the Mac, and lost that file on Android. | One size and time lookup per file; only changed files are read. |
| A finished file is finished | What arrived stays where it is, whatever happened to its source since. | The receiver may hold the older version. |
| `files.resume.wait` with the folder's ID | Reading a cut-off file again can take longer than the 15 seconds a folder's first answer has. | One outer message at once and every 30 seconds. |
| A manifest a receiver refuses is followed once by the first one | A 1.1 receiver only takes the manifest it knows; the rest of the folder still arrives. | Files that changed fail there, as before. |

- **Receiver.** A cut-off file over 1 MiB stays as its part file. The journal names what of it is on stable storage, every
  64 MiB and when the folder is interrupted. Before the answer its bytes are read again, through the same open file that is
  written to afterwards (Mac, session client), in the folder the manifest puts it in.
- **Sender.** It reads the same bytes of its own file before it offers the entry. A few MiB at a time on Android and the Mac,
  so a cancel is not held up. The running hash goes on from there, so the whole file is still checked at the end.
- **What a journal may name.** A path or name read from a journal passes the rules of a new one, every folder on the way
  must be a folder and not a link, and only part files are ever deleted.

## After a restart

What was being sent is on the sender's disk from the start, so a crash loses nothing either. Owner-only, never in a backup,
gone when the transfer ends, and after 24 hours at the latest. Paths or content URIs, names, sizes, change times, hashes
and progress; never contents.

| | Single files | Folders |
| --- | --- | --- |
| Android | `waiting-files.json` (also files for a computer that was away) | `folder-sends/<id>.plan` and `.done`, from before the first offer |
| Mac | `waiting-sends.json` (also sends to a device that was away), and folders until they are accepted | `FolderTransfers/<id>.json` and `<id>.entries` |
| Session client | `send-resume`, and `send-confirming` for the few files whose last byte has gone | `folder-sends`, `folder-send-<id>` |

The receiving side: `folder-transfers/<id>.journal` (Android), `FolderReceives/<id>.journal` (Mac), `folder-receives` and
`folder-receive-<id>` (session client).

- A file is hashed again before it goes on, so one that changed meanwhile goes whole.
- A file whose every byte had gone when the app stopped may have arrived. It is reported and not sent again.
- **Android read access.** Bridgey takes Android's lasting grant for a file where the other app offers one, and gives it
  back when the file is done. A file it can no longer read is not sent; a notification says so and asks to share it again.
  A folder whose access is gone ends as "Bridgey lost access to the folder" instead of failing file by file.
- **Mac.** The app is not sandboxed, so there is no security-scoped access to renew. Bookmarks find a file that moved.
- **Cancel** removes the entry here and the partial there. When the other device is away it hears once it is back
  (`late-cancels.json`; in the session client the list in `send-resume`).
- **The session client** ends an interrupted file with `FileFailed` and the reason `waiting`, and a folder with the state
  `paused`. The same transfer goes on by itself. `Client::retry_file` (`bridgey_retry_file`) and `retry_upload` try now;
  `Client::set_auto_resume` (`bridgey_set_auto_resume`) turns it off. A client with `manual_connect` (a share extension)
  keeps no list. The iOS app has a list of files of its own, because iOS suspends it, so there only folders go on by
  themselves (`bridgey_set_auto_resume` with 2): one list, so a file never goes twice.
- **Guests** resume nothing. A file that is cut off ends there, and what waited for a device goes when it becomes a guest.
- **The `bridgey` command** does not use this: between machines a batch resumes on its own
  ([cli-machines.md](cli-machines.md)), and `bridgey send` continues when it is run again.

## Not covered

- Resuming into another receive folder: the partial stays put and expires.
- Clipboard files.
- Previews fetched from Phone files: they start again.
- The `bridgey` command keeps a partial for its 24 hours even when the sender cancelled it while away.
- Measured gains on real Wi-Fi and phones. The stress harness ([testing-stress.md](testing-stress.md)) checks resume
  live against the Mac app and the Android app (cuts, stalls and restarts of either side), over loopback and an
  emulator.
