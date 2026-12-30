# Send to device

**Send to device** replaced Android's two share targets in 0.10 Beta 27. The launcher name is **Bridgey** in English and Russian.

A link previously went to the selected device, could sit silently in its menu bar, and could be declined if another link was already there. Shares now own a named destination and show the outcome.

## Destination and controls

The sharing device chooses among connected, trusted devices with the required feature enabled at both ends:

1. The unlocked device with input in the last two minutes, using the freshest recent-input estimate. Most recent wins; device ID breaks exact ties.
2. The device this sender last shared to successfully, if connected and eligible.
3. The only eligible connected device.
4. Otherwise, show the list.

**Settings > Sharing > Files > More options > When I share** chooses **Send to the device I'm using** (default) or **Always ask**. This choice and the last successful destination stay on this phone. Always ask preselects the suggested device without sending. Offline devices stay visible; an offline computer can be chosen for files only (see Files below).

Automatic sending has a visible 1.5-second grace period with **Change** and **Cancel**. Backgrounding pauses it; returning starts a full grace period. Change cancels automatic sending and opens the list. The destination and authenticated session are fixed before dispatch. A disconnect, replacement session or permission change fails that attempt instead of choosing another device. Retry is an explicit action and may use the named device's new session. Rotation preserves the operation; process death requires a fresh choice.

Links request browser opening. Unset **Open links from other devices right away** now means on; explicit off stays off. With it off, the newest link replaces the parked one and the phone explains how to find it in Bridgey's menu bar. Explicit shares keep the three-second per-sender rate limit. Browser failures, rate limits and delivery timeouts get visible results. Opened, copied and completed file sends close the sheet after 1.6 seconds. A parked link keeps its directions visible until Close.

Plain text uses the named device's Clipboard grant and normal delivery acknowledgement. `share_receive_draft1` adds `clipboard.share`, which shows a small notification with only the sender name. Older Macs receive `clipboard.update`. Text over 32 KiB asks to be sent as a file. Files use the normal transfer queue; the sheet follows its own batch and retries only failed files.

A device whose switch is off on this phone can be chosen too: the button then reads **Turn on Files** (or Links, or Clipboard). With Bridgey off, the sheet offers **Turn on Bridgey** and shows the list as devices come back; nothing is sent without a tap.

Servers are listed for files only, after the computers and only while connected. They are never suggested, never sent to by the countdown and never offered in Android's share sheet by name.

## Files: progress, background and waiting

The sheet shows real progress, with **Cancel** and **Continue in background**. Another app's file is readable only while the sheet that received it is open, so before sending, the read grant is passed to Bridgey's connection service, which outlives the sheet. Where Android refuses to pass it on, the file is copied to `files/shared-files` (private, never backed up), as long as 256 MB stays free on the phone. If neither works, the file still goes, but the sheet says to keep it open and does not offer the background. A copy is deleted once no transfer needs it.

If the connection drops and the files resume by themselves, the sheet says so instead of offering Try again, so they are not sent twice.

**Send when it reconnects** keeps files for a computer that is away. Each one is a transfer row at once, waiting, with Cancel. `no_backup/waiting-files.json` holds their URIs, names and stage, never contents. The rules (`sharing/WaitingLedger.kt`):

- A file is marked as on its way before its first byte goes, so another reconnect does not send it again.
- If Bridgey's process ends while a file waits or is part way, the file waits again, provided its source can still be read. If the process ends after every byte went and before the computer confirmed, the file may have arrived: it is not sent again, and a notification says to check.
- After 24 hours, or when the source can no longer be read, the row goes. A notification says so, and the activity list records it.
- Links and text never wait. Folders and servers need a connection.

## Ways in

- Android's share sheet lists up to four paired computers by name (sharing shortcuts, Android 10 and later), the last one shared to first.
- **Send to device** is in the menu for selected text. It only reads the selection. A selection that is nothing but a web link opens as a link; anything else goes to the clipboard.
- Long-pressing Bridgey's icon offers **Send copied item**, **Send files** and remote control with the computer's name.
- `SendToMacActivity.sendUris` opens the sheet for files already on the phone.

## Presence and privacy

Presence is `device_presence_draft1`: a Mac sampler and publisher, an in-memory store on Android and shared vectors. [Smart device routing](smart-device-routing.md) reads the same state.

**Mac Settings > Phone > Notifications > Share when I'm using this Mac** starts on and can be turned off. Sampling runs only while a trusted, compatible protocol-2 phone subscribes. Agent devices and Mac peers cannot subscribe. The Mac reads aggregate idle time, without keys, foreground app names, screenshots or browsing history. Lock and sleep report unavailable immediately.

Samples carry active/idle/locked/unknown and whole seconds since input. Android uses its own monotonic arrival time, expires samples at 20 seconds, and adds sample age to the input age. Sequence fences reject reordered packets and survive same-session opt-out. Reconnect, disconnect and forgetting invalidate old samples. See [the contract](protocol-contract.md) and [shared vectors](../protocol/test-vectors/device-presence-v1.json).

Link activity now records the sending session's device ID and name, independently of the selected device.

## Exported share activity

Any foreground app can explicitly launch Android's exported share activity. Android does not establish that a share came from a deliberate tap in another app. The residual risk is that an app can present a share and, after the visible grace period, send arbitrary text, an HTTP(S) link or a readable external content URI to an already trusted and permitted device. A link could open an unwanted web page. No custom URL scheme is executed, no internal/file URI is accepted, and no new trust or grant is created. ACTION_SEND, SEND_MULTIPLE and PROCESS_TEXT (selected text only) are the only accepted actions. A device named in the intent, by a sharing shortcut or by Bridgey itself, is a hint any app could write: it must be a paired device, the grace period still applies, Always ask still shows the list, and a server is only selected. The primary-user check and both devices' existing feature grants remain required. **Always ask**, Change and Cancel let the owner prevent automatic sends.

## Validation

Test builds use their own app and bundle IDs, support folders, ports and Handoff preference domain, so an acceptance run never touches an installed Bridgey, a real phone setting or a real pairing. Release signing identities are not used.

The throwaway Mac's debug controls add `share-presence` (active/idle/locked/system), `share-links-now` (on/off) and `share-browser` (an absolute executable path). They run only with `BridgeyTestInstance`; the browser hook opens links in a test browser. Forced presence tests exercise the real publisher, encrypted session, phone store and routing. They do not prove transitions across three physical Macs.

Unit, contract, vector and screenshot tests pass. Not checked live: opening a link on the active Mac, Always ask, the lock and idle fallback, offline rows, and performance.

The PNGs below are **rendered Robolectric fixtures** of the first version, not live emulator evidence. They predate later wording changes. They show the actual Compose sheet at 390 × 844 dp. Both palettes, active/preselected and offline rows, grace, failure, success and long names were inspected. No visible text or button clipping was found. Timing and performance are not certified from these images.

| Light | Dark |
| --- | --- |
| ![Rendered light chooser](screenshots/share-flow/rendered-chooser-light.png) | ![Rendered dark chooser](screenshots/share-flow/rendered-chooser-dark.png) |

[Grace](screenshots/share-flow/rendered-grace-light.png), [failure](screenshots/share-flow/rendered-failure-dark.png), [success](screenshots/share-flow/rendered-opened-light.png), [long name](screenshots/share-flow/rendered-long-name-dark.png).
