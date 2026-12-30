# Bridgey on iPhone and iPad

What the iOS app does and what iOS doesn't let it do. **The app is not published**: it is not on the App Store or
TestFlight, and you can only build it yourself ([ios/README.md](../ios/README.md)).

## First slice (I1)

- Setup: the name other devices see, then why Bridgey needs Local Network access, before iOS asks.
- Discovery and pairing (protocol 2) with the Mac, Android and Windows apps: devices on the same Wi-Fi, or an
  address typed in. While a pairing screen is open, other devices can pair with this one.
- The device home: paired devices with their status, live cards (pairing requests, links, files on the way), the
  activity stream and the send bar.
- Clipboard text both ways. Received text goes onto the clipboard (Settings > Copy received text).
- Files both ways: the Files picker to send; received files land in the app's Documents folder, which the Files
  app shows as On My iPhone > Bridgey.
- Links both ways. A received link waits on a card (Settings > Open links right away opens it at once).
- Share > Bridgey in any app: text, a link or up to 20 files. If the device can't be reached, the items are kept
  and sent the next time Bridgey connects to it.
- Settings and About (version, build, the upstream credit, and the limits below).

The session runs in `bridgey_core` (rust/client). Files and links were added there for this slice, on the wire
the apps already speak (`files.v1` JSON chunks, `quick.request` with feature `links`), so the Windows app can
use them too.

## What iOS doesn't allow

- **Background.** Bridgey connects while it is open. iOS suspends an app soon after it leaves the screen, so the
  session ends then (files already on their way get the short time iOS grants to finish). It reconnects when the
  app comes back. Nothing arrives while Bridgey is closed; there is no background networking mode for this.
- **Clipboard.** iOS lets an app read the clipboard without asking only when the person taps a system Paste
  control, so sending the clipboard is a tap on Paste in the send bar. There is no automatic clipboard sending
  from iOS. Writing received text is allowed at any time the app runs.
- **Local Network.** iOS asks once. If it's refused, Bridgey can't find or reach anything and says so, with a
  button for Settings. Multicast needs an Apple entitlement, so discovery goes through the system's Bonjour.
- **Input.** Other devices can't control an iPhone or iPad: there is no public API for injecting touches or keys
  into other apps. Bridgey doesn't offer it, and never sends a key or capability that would make another app offer it.
- **Phone features in the background.** Notifications, messages, calls and ringing show only while Bridgey is open;
  nothing arrives, rings or is announced while it is closed, for the reason above.
- **Calls.** The call card answers, declines and hangs up on the phone. There is no CallKit: the iPhone itself
  doesn't ring for the phone's calls and the call's audio stays on the phone.
- **Media.** iOS doesn't let an app see or control what other apps play, so no device is offered a player here. The app
  shows and controls what plays on a computer. An Android phone sends its player only to Macs.
- **Bluetooth.** Linking for codes advertises the phone's service while Bridgey is open, and iOS lets an app
  advertise only service UUIDs. The simulator can't advertise, so this is untested on hardware.
- **This device's screen.** iOS shares it only through its own picker, asks each time, shows a red mark while it runs and
  stops it on the lock screen. Nobody can start it from another device, and there is no unattended access. Apps can leave
  protected content out. [How it works](#this-devices-screen).
- **Clipboard in the background, screenshots and copied images.** iOS tells no app that something was copied or that a
  screenshot was taken while another app is open, so nothing goes by itself and there is no Last screenshot button.
  Pictures go as files.
- **Notifications of its own.** Nothing arrives while the app is closed, so apart from the reminder of an unsaved
  recovery key there is no notification: not for a received file, a pairing request or a file that failed. They show
  in the app. iOS lets no app read other apps' notifications, so the notification history holds only what an Android
  phone sent.
- **Quick Settings, widgets and shortcuts** that send in the background, and Update all: the first need the session, the
  second is TestFlight's and the App Store's job.

## Second slice (I2)

Everything here works while Bridgey is open, as the rest of the app does.

- **Screens.** An Android phone's screen and a Mac's screen, full screen, letterboxed, and control of it when that
  device allows: touches, Back, Home and Recents and typing on a phone; clicks, right clicks, drags, scrolling and
  typing on a Mac. The phone or Mac decides who may look and control (its grants and Unattended access); Bridgey here
  only asks. A phone that shares by accessibility screenshots shows "Slower mode". The session's `bridgey_screen_frame`
  hands each whole H.264 frame to a thread of its own; VideoToolbox decodes it onto an AVSampleBufferDisplayLayer, so
  frames never pass through JSON or the event queue. The library numbers, coalesces and paces the input (the shared
  contract in [screen-control-core.md](screen-control-core.md)).
- **The phone's text messages.** Conversations (unread first), a conversation, replies, a new message, pictures,
  Mark as read. Off until chosen, as on the Mac and Windows; Keep conversations keeps them in a protected file.
- **The phone's files.** Places, folders, photos and recent documents; downloads to this device's Bridgey folder in
  the Files app, and uploads from the Files picker into the folder being browsed.
- **Notifications, codes and calls.** The phone's notifications as cards with its own actions and replies, Dismiss,
  and Copy code for one-time codes found on this device. A call shows on a card with the phone's own Answer, Decline
  and Hang up.
- **Battery and find device.** Each device's battery on its chip, this device's battery on theirs; Ring a device, and
  a loud sound here when another device rings this one.
- **Connect away from home.** The shared client's Connect anywhere runs on iOS too, so paired devices are reachable
  off this Wi-Fi while Bridgey is open.
- **Russian.** Every string in English (UK) and Russian; the build fails on one without Russian.

**Who sees what.** The same feature key means different things to different apps: a computer reads `screen_draft1` from any
device as "this phone shares its screen" and `phone_control_draft1` as "and can be controlled", while an Android phone
reads `screen_control_draft1` as "this Mac shows its screen". So each paired device gets its own keys, by the platform it
announced on the network:

| Device | To see its screen | To let it see this one |
| --- | --- | --- |
| Android phone | `screen_draft1`, `phone_control_draft1` | `screen_control_draft1` |
| Mac | `screen_control_draft1` | `screen_draft1` |
| Windows PC, Linux computer | none: they share no screen yet | `screen_draft1` |
| iPhone, iPad, server | none | none |

`phone_control_draft1` never goes to a computer, so no app is offered control of an iPhone or iPad.

## This device's screen

Off until **Settings > Share this screen** is on; each device has its own switch too. Then a Mac, a Windows PC or a Linux
computer that shows phone screens, or an Android phone with See Mac screens on, can ask while Bridgey is open, or the person
starts it with **Share screen** on the device. Either way iOS's own picker starts it, every time. View only.

**The broadcast extension holds its own connection.** ReplayKit gives the screen's pictures to a Broadcast Upload extension, a
process of its own (`ios/BroadcastExtension`). There were two ways to get them to the other device:

| Option | Why not, or why |
| --- | --- |
| The extension hands frames to the app through the App Group, and the app sends them on its session | iOS suspends the app seconds after another app comes to the front, which is exactly when a screen is worth sharing. The share would stop as soon as the person left Bridgey |
| **The extension runs its own `bridgey_core` session** (chosen) | iOS keeps the extension running for as long as the broadcast lasts. It needs the pairing data, which the Keychain group already shares with the Share extension |

What follows from it:

- **One session per device.** Both ends keep a single session for each pair of devices, so the app lets go of the chosen device
  while a share runs (`bridgey_hold`) and takes it back afterwards. Other devices stay connected to the app. Files for the
  device meanwhile wait and go after the share.
- **The screen and nothing else.** The extension's session offers one feature key (`bridgey_set_features_only`), so the device
  sees clipboard, files and the rest as off until the app is back.
- **The pairing data is read only** in both extensions (`ReadOnlyStore`), so a long share can't write back a device the app has
  forgotten meanwhile.
- **App and extension** tell each other three things through the App Group: the app writes who may see the screen just before
  the picker opens (used once, for 10 minutes at most), the extension writes how it is going at least every 2 seconds, and a
  Darwin notification says that something changed or that the person pressed Stop.
- **No remote network.** The extension dials the device on the local network or at an address that worked before. It does not run
  Connect away from home.

**Memory.** iOS ends a broadcast extension at about 50 MB. Each picture is scaled into a small buffer at once (the long side at
most 1,600 pixels, 1,920 for an Android phone), so ReplayKit's full-size buffers are never kept. Each pool holds at most 5 small
buffers of about 2 MB, two pictures at most are in the encoder, and the pacing keeps about a quarter of a second of video
unsent. The drawing code and its font are left out of the target.

**What ends or changes it.**

| What happens | What Bridgey does |
| --- | --- |
| The device is turned | The picture is turned upright before it is encoded, and a key frame of the new size follows. An Android phone gets `display.geometry` first |
| The screen stands still | Nothing is sent but the statistics. A key frame the viewer needs is made from the last picture |
| iOS pauses the broadcast | After 10 seconds the share ends |
| The lock screen, or iOS's own Stop | iOS ends the broadcast; the viewer hears `ended` |
| Stop in Bridgey | The viewer hears `user` |
| The viewer stops, or closes its window | The broadcast ends, and iOS's alert says who stopped |
| The connection is lost | The broadcast ends. As everywhere, nothing resumes by itself |
| Not now on the request | The viewer hears `declined` |
| Another device asks during a share | It hears `busy` |
| The other device doesn't show screens, or can't be reached for 25 seconds | The broadcast ends and says so |

**An Android phone has to ask.** Its viewer shows only the answer to its own request, and the request it sent to the app ends with
the app's session. So after Start sharing, the person taps See screen on the phone (again); this device waits 2 minutes for it.

The sending side is in the shared client (`rust/client/src/share.rs`), so Windows and Linux can use it for their own screens. On
the wire it is what an Android phone and a Mac already send.

## Third slice: what 1.1 brought

- **Clipboard history**, 7 days of text with search and pins, off until turned on. A one-time code by itself is not kept.
- **Files that wait.** Files for a device that is away wait up to 24 hours and go when Bridgey next connects to it. A file cut
  off by the connection, or by leaving the app, waits too and goes on from where it stopped.
- **Photos and videos, folders and a new photo** from the paperclip. Photos come through iOS's picker as the original files, with
  no access to the library. A folder leaves hidden and system files out.
- **Files sent together** share one card with one Cancel. A failed item can be sent again, and a deleted row brought back.
- **Notification history** of the phone's alerts, 7 days, off until turned on, without one-time codes and calls. A tap on an
  alert shows it in full.
- **Media controls** for what plays on a Mac, a PC or a Linux computer, off until turned on.
- **Calls**: the phone's recent calls and contacts, and a call placed by the phone, off until turned on.
- **Disconnect** keeps a device off until Connect. Ringing here stops after a minute. Links and numbers in a text can be tapped,
  and the phone's folders can be searched.

Left out: device names in iOS's share sheet, renaming a paired device, pairing by QR code, and New Folder on the phone (not in
the shared client yet).

## Accounts and Continue with Tailscale

**Not in any build yet:** `ACCOUNTS_ENABLED` in `rr-edition.properties` is 0, so the apps and the shared code are built without it.

**Settings > Account** puts this device on the person's own signed list of devices, with an account or with Tailscale alone. Off
until chosen. Setup only offers **Restore my devices**, for a list that is already there, and never asks for an account.

- **The library does the checking.** `bridgey_core` keeps, signs and merges the list and changes who is trusted
  ([session-client.md](session-client.md)). `AccountModel` asks for Face ID or the passcode right before each op that needs it, calls
  the two services (`AccountService`) and shows the screens in `ios/Bridgey/Account`.
- **The services** come from `ACCOUNTS_SIGN_IN_URL` and `ACCOUNTS_BOX_URL` in `rr-edition.properties`. While either is empty, Google and
  email are hidden. Continue with Tailscale needs neither.
- **Google** opens in the system's sign-in sheet (`ASWebAuthenticationSession`). Email and password stay in the app. An account made
  with Google is deleted on the service's own page, because an iPhone has no other way to confirm a Google account.
- **Only while Bridgey is open.** Requests from new devices, changes from the others and writes to the account wait until then.
- **Without a passcode** nothing can be added, removed or restored, and no recovery key made.
- **The recovery key** has no way past it but typing its last four characters. Until then it is the first thing in Account, behind the
  lock (`recovery.show`), no device can be added, and one quiet notification a day says so (provisional, so iOS asks nothing). A new
  key asks for the present one. Without it the list starts again: the old list signs its box away, which is sent once the new key is
  saved. Bridgey closed before that asks "Replace it?" about the copy of the earlier list.
- **Remove** asks about the devices the removed one had added before anything happens, writes the box at once, then offers to sign
  out the other devices. One yes from the lock covers both steps of one Remove, for a minute.
- **A second device under one ID** is shown as not trusted, with who added it, and removed by its entry. A device that left by itself is
  shown with each one it had added: Keep or Remove.
- **Questions that a thief could cause** never open by themselves and are never answered by closing them: a list started again by
  another device, and a box that was deleted. They wait on a card and in Account.
- **Starting again with the recovery key** shows a row for each membership, with who added it and when. It ticks none beforehand, since
  those that are ticked are trusted without a yes, and of two that claim one ID it takes at most one.
- **Sign in again.** The service asks for the password or Google before some calls (`sign_in_again`). The app saves the new tokens, ends
  the older sign-in and goes on with what it was doing. Work in the background only shows a row for it.
- **One token refresh at a time,** in the app alone; the extensions have no part in the sign-in. An answer that comes after the
  sign-in has changed is dropped.

**What an app can tell about Tailscale.** iOS tells no app which others are installed unless they have an address scheme to ask for,
and Tailscale documents none, so "not installed" and "not connected" can't be told apart. Connected can: the tunnel then has an address
in Tailscale's own IPv6 range, `fd7a:115c:a1e0::/48`. Its IPv4 range is no proof, since carriers and other VPNs use it too. So there is one
state for both, **Tailscale isn't connected**, with a button to Tailscale's App Store page, where iOS shows Open or Get. The screen
goes on by itself once the tunnel is up. An iPhone can't ask Tailscale who anyone is, so a computer has to check a device that a phone approved.

**Joining.** An invite can't name an iPhone yet, so a new iPhone or iPad joins on the same Wi-Fi or over Tailscale, or with the
recovery key. It can approve a new device from anywhere, with Connect away from home on.

**Where it is kept.** The list with its keys and the sign-in are in the app's own Keychain group, which the Share and broadcast
extensions can't read, on this device only and never in a backup that moves to another one. The access token and a recovery key
are in the app's memory only; the library keeps the key beside the list until it is saved. A copied recovery key stays on this
device's clipboard for two minutes. The Keychain outlives a deleted app, so a reinstalled Bridgey is still on the list.

**A device that comes through the list** starts with **Screen** and **Share this screen** off for it here.

Not here yet: settings and each device's switches don't follow to an iPhone, which has no settings sync.

## How I2 is checked

On a Mac, by `scripts/rr/build-ios.sh`:

- Unit tests of each feature's model against a fake client.
- Real bridgey_core sessions through the Swift wrapper in the simulator, against a client that answers as a phone
  and a Mac (`simulatePhoneForTests`): the phone's and the Mac's screen with frames decoded by VideoToolbox and the
  input arriving at the other end; conversations, a send to delivered, contacts and a picture; places, a folder, a
  download checked byte for byte and an upload; notifications with a code and a reply, removal, battery and find
  device both ways; Connect anywhere starting, exchanging `connect_draft1` and setting up the pair secret with no
  control service (nothing leaves the Mac).
- The touch mapping against the `letterbox` vectors of `display-v1.json`.
- A whole share of this screen: pictures in, the real encoder and the extension's own session, a viewer that decodes them, a
  turn, and the viewer's Stop. Connect away from home with the local network cut (`bridgey_set_lan_for_tests`).
- UI tests against the scripted phone (`peer --phone`) and Mac (`peer --mac`): pairing through the Pair sheet, the
  phone's screen with Slower mode and control, the Mac's screen with a click, Text messages turned on and a reply
  delivered, a folder browsed and a file downloaded, notifications with a reply, the call card, ringing both ways,
  battery on the chip. The script then checks the peers' side: the text, the touch, the click and the ring arrived.
- Every string has Russian (`scripts/rr/ios-l10n.py`), and screenshots in light and dark on iPhone and iPad.

## Not covered yet

- **Accounts:** nothing has run against the real services, and signing in with Google, Face ID, the Keychain groups and the
  Tailscale check need a real, signed device.
- A run on a real iPhone or iPad: the tests run on the simulator, and the app isn't signed. Hardware decoding speed, Bluetooth advertising and the battery reading are
  therefore unmeasured.
- Pairing with the shipping Mac, Android and Windows apps: the UI tests pair with scripted peers that speak the
  same protocol through the same shared client, and the shared client has paired with the Android app before
  (session-client.md).
- **Sharing this device's screen on a real iPhone or iPad.** ReplayKit doesn't run in the simulator, so the tests feed
  pictures to the extension's session themselves. Still to check on a device: memory during a long share of a busy screen,
  which way a turned device's picture comes out, what the lock screen does, and the switch from the app's session to the
  extension's with each shipping app.
- Seeing an iPhone's or iPad's screen on another iPhone or iPad.
- Self-update: iOS apps update through TestFlight and the App Store.
