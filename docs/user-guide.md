# User guide

Bridgey by Round Robin connects your phones, Macs, Windows PCs, Linux computers and servers over your
own Wi-Fi, and away from home through Round Robin's connect service (on by default, see
[Connect away from home](#connect-away-from-home)). It has no account. This guide covers the common tasks. For what has
been tried on which devices, see [compatibility](compatibility.md).

Contents: [install](#install), [pair](#pair-two-devices), [clipboard and files](#send-the-clipboard-and-files),
[notifications](#notifications), [calls](#calls), [codes from messages](#codes-from-messages),
[remote control](#remote-control), [connect away from home](#connect-away-from-home), [updates](#update-channels-and-updates), [permissions](#permissions),
[reset](#reset-local-data), [uninstall](#uninstall), [troubleshooting](#troubleshooting).

## Install

The apps are on the
[releases page](https://github.com/round-robin-solutions/bridgey/releases) of
`round-robin-solutions/bridgey`. Each release has an Android APK, a Mac DMG and ZIP,
Windows installers, Linux packages and a `SHA256SUMS` file.

Quick ways in: on a Mac, `brew install --cask round-robin-solutions/tap/bridgey-rr`; on Android,
[Obtainium](#android-with-obtainium) keeps the app updated from the same releases. The steps below
use the files directly.

### Android

1. On the phone, open the releases page and download the file ending in `-Android.apk` from the
   newest release without a "Pre-release" label.
2. Open the file. Android asks you to allow installs from that app (your browser or Files). Allow it
   for this install.
3. Open **Bridgey RR** (the launcher name) and follow the welcome screen.

To check the download, compare its SHA-256 with the line for that file in `SHA256SUMS`.
Android requires every update to be signed with the same key as the installed app, so Bridgey only
installs updates from its own releases.

Bridgey supports Android 8.0 and later.

#### Android with Obtainium

[Obtainium](https://obtainium.imranr.dev) installs and updates apps straight from GitHub releases.
With it installed, open one of these links on the phone. It adds Bridgey with the right release
filter for the channel, and Android still shows its own confirmation for every install.

<!-- obtainium:start markdown -->
[Stable](https://apps.obtainium.imranr.dev/redirect?r=obtainium%3A%2F%2Fapp%2F%257B%2522id%2522%253A%2522in.roundrobin.bridgey%2522%252C%2522url%2522%253A%2522https%253A%252F%252Fgithub.com%252Fround-robin-solutions%252Fbridgey%2522%252C%2522author%2522%253A%2522Round%2520Robin%2522%252C%2522name%2522%253A%2522Bridgey%2520by%2520Round%2520Robin%2522%252C%2522additionalSettings%2522%253A%2522%257B%255C%2522includePrereleases%255C%2522%253Afalse%257D%2522%257D) | [Beta](https://apps.obtainium.imranr.dev/redirect?r=obtainium%3A%2F%2Fapp%2F%257B%2522id%2522%253A%2522in.roundrobin.bridgey%2522%252C%2522url%2522%253A%2522https%253A%252F%252Fgithub.com%252Fround-robin-solutions%252Fbridgey%2522%252C%2522author%2522%253A%2522Round%2520Robin%2522%252C%2522name%2522%253A%2522Bridgey%2520by%2520Round%2520Robin%2522%252C%2522additionalSettings%2522%253A%2522%257B%255C%2522includePrereleases%255C%2522%253Atrue%252C%255C%2522filterReleaseTitlesByRegEx%255C%2522%253A%255C%2522%255B0-9%255D%252B%255B.%255D%255B0-9%255D%252B%255B.%255D%255B0-9%255D%252B%28-rr%255B.%255D%255B0-9%255D%252B%29%253F%28-beta%255B.%255D%255B0-9%255D%252B%29%253F%2524%255C%2522%257D%2522%257D)
<!-- obtainium:end -->

Stable follows releases not marked "Pre-release". Beta follows Stable and Beta releases. Nightly
(`python3 scripts/rr/obtainium.py links --channels nightly`) follows every build.

### Mac

With Homebrew:

```sh
brew install --cask round-robin-solutions/tap/bridgey-rr
```

The cask comes from [round-robin-solutions/homebrew-tap](https://github.com/round-robin-solutions/homebrew-tap).
It installs the newest Stable release and removes the download
quarantine flag from the app, because the app is ad-hoc signed and not notarised yet. Homebrew 6 and
later asks you to trust a third-party tap; naming the full cask as above trusts just that cask. The
app updates itself afterwards, so `brew upgrade` leaves it alone; `brew uninstall --cask --zap
bridgey-rr` removes the app and its data.

With the DMG:

1. Download the file ending in `-macOS.dmg` and open it.
2. Drag **Bridgey by Round Robin** to Applications.
3. The first time, right-click the app and choose **Open**, or open System Settings > Privacy &
   Security and press **Open Anyway**. The app is not yet signed with an Apple Developer ID, so macOS
   asks once.
4. Allow **local network** access when macOS asks. Bridgey needs it to find and reach your other devices.

Bridgey needs macOS 13 or later.

For a menu-bar panel with two columns, set Settings > App > General (More options) > **Panel layout** to **Wide**.

The edition installs next to the original Bridgey. Both listen on the same port, so quit one
before you run the other on a Mac.

## Pair two devices

Keep both on the same Wi-Fi. Open Bridgey on both.

1. On the Mac, the menu-bar panel lists nearby devices. On the phone, open **Settings > Devices > Pair a new
   device** (or tap **Add** on the home screen).
2. Choose the other device. Either side can start.
3. Both screens show a six-digit code. Press **Codes Match** (Mac) and confirm on the other device only if
   the two codes are the same. If they differ, cancel: someone else may be on the network.

After this the devices reconnect on their own. To stop trusting a device, open it and choose
**Forget** (it must be forgotten on both sides to be gone everywhere).

To take a device off for a while, click its chip in the Mac's menu-bar panel and choose **Disconnect**. It stays off,
also after Bridgey restarts, until you choose **Connect** there.

### The panel on the Mac

Click Bridgey's icon in the menu bar. From top to bottom:

- **Your devices.** The ring shows whether a device is connected, connecting, nearby or away. A click picks the device
  Bridgey sends to and opens its menu: how it is connected and its battery, then **Ping**, **Find**, **Show Screen**,
  **Take a Photo**, **Phone Files**, **Device Settings** and **Disconnect**, each where the device supports it. A device
  that is not connected offers **Connect** or **Pair**.
- **What needs you:** calls, codes, links, updates and files on their way.
- **The last things that moved.** Scroll for more.
- **Media** from all your devices, while something plays.
- **Messages, Calls, Clipboard, Transfers and Tray.** A button shows only when its feature is on. A dot means unread
  texts or files on their way.
- **The send bar.** The arrow sends what you copied; you can also drop files on it. The **+** sends files, the copied
  link or the current browser tab.

The round arrow at the top looks for devices again. The gear has Settings, Transfers and **Quit Bridgey**.

## Send the clipboard and files

### Clipboard

- **From a Mac:** copy on the Mac. With "Automatic clipboard" on (default), it reaches your other
  devices without a tap. The Mac shortcut for "Send clipboard" is Control-Option-C (you can change it in
  Settings).
- **From the phone:** while Bridgey is open it is automatic. Otherwise tap **Send copied item** in the
  Bridgey notification, or add the **Send copied item** tile to Quick Settings. Android does not
  let an ordinary app read the clipboard in the background (Android 10 and later); see
  [why](rr-edition.md#automatic-clipboard-and-why-it-is-not-fully-automatic-from-the-phone).
- **Images and files:** copied images, videos and files move too: up to 25 MB as soon as you copy, larger ones
  when you paste. On the phone they are part of Settings > Sharing > **Clipboard**; the Mac has a **Copy images and
  files** switch there. If you had turned them off on the phone, the Clipboard card says "Text only": turn Clipboard off
  and on to include them. This works between two Round Robin edition apps. With the original Bridgey only text up to
  32 KiB moves.
- **Last screenshot or recording:** the small button beside **Send copied item** in the Bridgey notification sends the
  newest screenshot or screen recording on the phone, whichever is newer, to the computer you are using. Tap it again to
  send it again. A screenshot can be pasted there straight away; a recording goes as a file, with its progress. The first
  tap asks for photos and videos: allow all of them, since Android never shows Bridgey a new screenshot when you choose
  only some. If a recording is still being saved, Bridgey waits up to 10 seconds for it. For the first 10 minutes after
  you install Bridgey the button is called **Last screenshot**.
- **Clipboard history on the phone:** the clipboard button at the top of Home lists the text and images Bridgey
  sent or received in the last 7 days. Tap one to copy it again. The ⋯ menu, or a long press, has Send to,
  Share, Pin and Delete, and Open for a link. Pinned items stay until you unpin them. Passwords, codes and
  files are never kept. To stop keeping clips, turn off **Keep new clips** there, or **Keep clipboard history**
  in Settings > Privacy. The Mac has the same list: **Clipboard** in the menu bar panel.

Anything marked sensitive (for example by a password manager) is not sent.

The connection notification can be swiped away on Android 14 and later: it stays away until a device
connects or disconnects. While nothing is connected it offers **Retry now**. **Turn off** leaves a
"Bridgey is off" notification with **Turn on**.

**Links:** a link sent to the phone, for example from the browser extension, arrives as its own
notification. Tap it to open the link, or use **Copy** or **Share**.

When Bridgey can identify the current phone clipboard, its connection notification
also offers **Open link**, **Call** or **Email**, below **Send copied item** when you expand it. These
actions open the item on this phone: Call fills the dialler for you to confirm,
and Email opens a draft. They do not send the item to a linked device.

Android limits background clipboard access. When the type is unknown, the
notification leaves that button out. Sensitive items and short code-like
numbers get no local action. On a local-action tap, Bridgey reads the clipboard
again with input focus; if it changed, the old action is refused. Clipboard text
is not shown in the notification or stored for these actions.

### Files

- **From the Mac:** drop files on the panel, or choose **Send Files** behind the **+** of its send bar.
- **From the phone:** tap the attach button in the send bar, or use Android's **Share** menu and
  choose your computer's name or **Send to device**. **Continue in background** closes the sheet while
  the files go. If the computer is offline, choose **Send when it reconnects**: the files wait on the
  phone for up to 24 hours, with Cancel in Bridgey.
- **From the phone to a server:** open the server's page and tap **Send file**, or pick the server in the list when
  you attach files. It saves them in `~/bridgey-inbox`. Files only: a server never gets your clipboard, links or
  notifications this way.
- **Shortcuts on the phone:** long-press Bridgey's icon for Send copied item, Send files and remote
  control. Select text in any app and choose **Send to device** from its menu.
- **Pick several files:** Shift-click the first and last file to select everything between them.
  Use ⌘-click on Mac or Ctrl-click with an Android keyboard to toggle separate files; add Shift
  to include another range. ⌘A/Ctrl+A selects loaded files, and Escape clears the selection.
  [All selection shortcuts and keyboard controls](file-selection.md).
- Several files go one after another in a queue. On the phone, files sent together share one card on
  Home: "Sending 30 photos to Work Mac", "4 of 30 sent". **Cancel** stops them all; **Show files** lists
  them, and each can be cancelled on its own. An interrupted
  send goes again by itself when the devices reconnect within 24 hours, or tap Retry. **Dismiss** removes only that card.
- **Where they land:** Android saves to `Download/Bridgey`. The Mac saves to `Downloads/Bridgey` by
  default; change it in Settings > Sharing > Files (Received files). A file never replaces an existing one.
- **On the phone, a received file's notification** opens the file, with **Share** and **Show in folder**. An APK
  opens Android's installer, which asks before it installs anything. Several files at once share one notification,
  which opens the folder. A file that could not be sent or received says so, with **Retry** when the phone can
  send it again.
- **Browsing the phone:** with Files on, your paired computers can also look through the phone's photos and folders.
  To stop that, turn off **Let other devices browse this phone** in Settings > Sharing > Files.
- **Folders sent to the phone:** Settings > Sharing > Files > **Folders sent to this phone** has one choice: choose on
  the sending device, ask on the phone each time, or always save to one of your places. When a folder with that name
  is already there, the phone asks. Removing a place offers **Undo** for a few seconds.
- **Hidden files in folders:** a folder skips hidden files (names that start with a dot, such as
  `.gitignore`) and system clutter (`.DS_Store`, `._` files, `Thumbs.db`). The phone always skips them, also when a
  computer downloads a folder from it. On the Mac, two switches in Settings > Sharing > Files (More options), "Include hidden files
  when sending folders" and "Include system files when sending folders", turn each on; both are off by default.

## Send from your browser

The browser extension sends the page you are on, or a link, from Chrome, Edge, Firefox, Brave or Arc to
a paired device.

1. **On the Mac:** Settings > Sharing > Links > **Browser extensions** > **Install**. **On Windows:**
   Settings > Media and actions > turn on **Browser extensions**.
2. Add the extension to your browser from the release's `-Chrome.zip`, `-Edge.zip` or `-Firefox.zip`
   ([steps](browser-extensions.md#install-by-hand)) until it is in the browsers' stores.
3. Click the Bridgey button, choose a device and **Send**, or right-click a link. **Alt+Shift+S** sends
   the page to the device you used last.

## Notifications

Phone notifications can appear on your computer. On a Mac:

1. On the phone, open **Settings > Notifications and calls** and turn on **Notification forwarding**.
2. Choose **Notification forwarding** and allow **notification access** for Bridgey in Android's
   own screen.
3. On the Mac, allow notifications for Bridgey when asked.
4. Under **Notification apps**, choose which apps may be shown on your computer. The apps that posted last are at
   the top, and you can search for the others.

With more than one computer, an alert shows on the one you are using and the others keep a quiet copy. When none is in use it
goes to your **Preferred device** (More options), or stays on the phone.

You can dismiss, act on or reply to a notification from the Mac when the phone app offers that.
Dismissals sync both ways. Click an alert on the Mac to read it in full in the Alerts window. That window
keeps nothing by default; **Keep alerts for 7 days** there (or in Settings > Phone > Notifications) turns it on.
A reply that could not be sent comes back as a notification with its text and **Copy**.

### Notification history on the phone

The phone can keep every app's notifications for 7 days, including apps you do not forward. It is off
until you turn it on, and it works with no computer connected.

1. Tap the bell at the top of Home, then **Turn on**. Allow **notification access** if Android asks. If **Notification
   forwarding** is on, allowing it also starts sending new notifications to your connected devices.
   The switch is also in **Settings > Privacy**, with **Clear**.
2. Choose **Latest** (by day), **By app** or **A to Z**. In the last two, tap an app to open its
   notifications. Search works in all three. Tap an app's icon to see only that app.
3. Tap a notification to open it, or its app once it is gone. Tap a long text to read all of it.
   Swipe to delete, with Undo. The ⋯ menu, or a long press, has Copy text, Share, Stop forwarding,
   Don't keep and Delete.

Apps you chose not to keep are in the page's own ⋯ menu, under **Apps not kept**. When an alert in
Home's activity has gone from the phone, its ⋯ menu has **Show in history**.

The history never leaves the phone: not to your computers, not in settings sync, diagnostics or
backups. It is encrypted on the phone. One-time codes are not kept; the row says "Sent a one-time code".
Notifications an app marks as secret, and ones that only show a state (music, downloads, a call in
progress), are not kept either.

## Calls

- **Call from the Mac:** copy a phone number, then choose **Call the Copied Number** behind the **+** of the panel's
  send bar, or press Control-Option-P. In
  apps with macOS Services, select a number and choose **Services > Call with Bridgey RR**. With
  **Calls** on and Phone access allowed on the phone, the call starts at once, except to an emergency number.
  Otherwise the phone shows a notification naming the Mac; tap it within two minutes to review the number in the dialler.
- **Call status and answer controls on the Mac:** on the phone turn on **Settings > Notifications and calls > Calls**.
  Android asks for Phone permissions. After that the Mac shows incoming and active calls with **Answer**, **Decline** and
  **Hang Up**. If you do not allow it, Calls stays on, says what is missing and offers **Allow**. It does not ask for
  contacts or call history, and Bridgey never dials emergency numbers itself.
- **Calls window:** a keypad, your phone's contacts and recent calls on the Mac. Turn it on in
  the **Calls** card on the phone (Settings > Notifications and calls) and the **Calls window** card on the Mac
  (Settings > Phone), and choose each computer under **Devices that can call** on the phone (and each phone on the
  Mac); the phone asks for Phone, Contacts and Call history then. Open it from the menu bar panel. Type digits or a name, then press Return to call; Option-Return starts a WhatsApp call through
  the phone's WhatsApp and Shift-Option-Return a WhatsApp video call. Command-1 and Command-2 pick the
  SIM. The phone places every call, so the call audio stays on the phone or its earbuds.
- **Start calls on speaker:** a switch in the phone's **Calls** card, off by default. Phone calls you start from a computer
  open on the phone's loudspeaker, unless a headset is connected. WhatsApp decides its own sound.
- **Quiet media during calls:** a switch in the phone's **Calls** card. What is playing pauses when a call starts and
  resumes after it, on the phone and on the devices you allow under it. It asks for the access it needs when you turn it on.
- **Phone links:** on the Mac, Settings > Phone > Calls > More options > **Phone links** > **Use Bridgey** sends `tel:` links
  from your browser to Bridgey.

## Codes from messages

When a text message has a one-time code, your computer can show "Code 482913 from HDFC Bank" with **Copy
code**. It is off by default.

1. **On the Mac:** Settings > Phone > **Codes from messages** > turn on **Show codes from text
   messages**. Choose **Read codes**: **On this Mac (private)** downloads a small model (253 MB, one
   time) and reads messages on the Mac. **Cloud (Cloudflare)** sends the message text to Round Robin's
   relay. See [the edition notes](rr-edition.md#codes-from-text-messages-draft-protocol) for the details.
2. **On the phone (Android 15 and later):** Android hides code text from apps it does not trust. Open
   **Settings > Notifications and calls > Codes from messages** and tap **Link to** your Mac (**Link this phone to a nearby device** while none is connected). The
   Mac advertises over Bluetooth for a minute, Android's own dialog finds it, and you tap **Allow**
   once. Turn on Bluetooth (and, if Android finds no Mac, Location) on the phone. The Mac asks for
   Bluetooth permission the first time.
3. **With more than one Mac:** the phone shows which Mac it is linked to and lets you pick which Mac
   to link.
4. The phone shows **Code access: allowed**, **hidden by Android** or **not linked**.

If linking does not work, the phone shows a one-time ADB command to run from a computer, with a Copy
button. Removing the link in Android settings may also turn off Bridgey's notification access.

Copied codes stay on the Mac, are marked so clipboard managers skip them, and are cleared after 60
seconds. Codes and message text are never written to logs or diagnostics.

## Text messages

Read and answer your phone's text messages on your Mac or PC. It is off until you turn it on.

1. On the phone, open **Settings > Notifications and calls > Text messages**, turn it on and choose your
   computer in its Devices row. Allow SMS access
   when asked; contacts access is optional (without it you see numbers instead of names).
2. On the Mac, open **Settings > Phone > Text messages** and turn it on. On a PC, it is **Settings > Text messages**.

Then:

- A text message notification on the Mac has a **Reply** field. Your reply goes through your
  messaging app when it can, or as an SMS. If replies from your messaging app do not arrive, turn
  on **Send replies as SMS** on the phone.
- **Messages** (from the menu bar panel, or by clicking a text notification) shows your
  conversations. Pick a conversation to read it and reply; use **New message** to write to a
  contact or a number. On a phone with two SIMs, choose the SIM next to the send button.
- Unread conversations come first, newest first, then the rest. **Unread** shows only those;
  opening a conversation takes you to the first unread message.
- Right-click a conversation, swipe it, or use the buttons above it to mark it read or unread, pin,
  mute (no banners on the Mac), archive or delete it. Click **Select** (or Command-click) to act on
  several at once. Command-F searches every message kept on the Mac, Shift-Command-U marks read or
  unread, Command-Delete deletes.
- Right-click a message to copy its text or code, forward it, see its details, or delete it.
- These choices stay on the Mac; your phone's messaging app is not changed. Two things reach the
  phone: marking a conversation read also uses your messaging app's own **Mark as read** while its
  notification is still showing (the window says when it did), and **Block on phone…** opens
  Android's Blocked numbers screen, where you add the number yourself.
- Deleting removes a conversation or message from this Mac only; it stays on your phone. A deleted
  conversation comes back when a new message arrives in it, and so does an archived one unless
  it is muted.
- When the connection drops while a text is going out, Bridgey says the phone didn't confirm it. It may have
  been sent, so Bridgey asks before it sends the text again.
- Group conversations can be read on the Mac; answer them on the phone.
- Your messages go only to your own paired computers, encrypted. Bridgey never becomes your default SMS
  app. Turning Text messages off, or forgetting the phone, deletes the copy on the Mac.

## Remote control

The phone can act as a touchpad, keyboard and slides remote for a Mac. It is off on both sides
until you turn it on, and only works between two Round Robin edition apps.

1. **Mac:** Settings > Control > **Remote control**: turn it on, and choose the phone in its Devices row. macOS asks for
   Accessibility access when it first becomes usable.
2. **Phone:** Settings > Control > **Remote control**: turn it on. The Mac's device page then shows a **Remote
   control** entry.
3. Start a session. While it runs, the Mac shows a pill at the top of the screen with **Stop**, and
   the menu-bar icon changes. Control-Option-Escape on the Mac also stops it.

The Mac keeps a 30-day session record (device, times and counts, never what you typed) that you can
clear in the same pane.

The other way round, **Share screen with other devices** (phone, Settings > Control) lets your computers, iPhones and iPads
see the phone, and control it once **Bridgey control** is on in Android's settings. It has one row per device: Default (follows **Unattended access**), Not shared, View only, Ask each time or Allow without
asking.

## Media on all your devices

With **Media controls** on (Settings > Sharing, on the phone and on the Mac), your own devices show and control each
other's music and videos:

- **On the Mac:** the menu bar panel shows what plays on your phones, your other computers and this Mac. With more than
  one, pick the device at the top. Play, pause, skip, drag the position and change the volume; a control the app does
  not offer is not shown.
- **On the phone:** a computer's page has the controls for what plays there.
- **The phone needs notification access** to see what its apps play. Without it the Mac says so. Bridgey does not read
  your notifications for this.
- **What the phone shows:** title, artist, artwork and the app's name, to your own Macs only. An app that is off in
  **Notification apps**, or left out of the notification history, is not shown. To share nothing, turn off Media
  controls on the phone.
- **This Mac's player:** Settings > Sharing > Media > **Player**. Automatic follows whatever plays.

Titles and artwork go only between your own paired devices, never to servers, and are not kept.

## Connect away from home

Your paired devices stay connected when they are not on the same Wi-Fi, with no VPN on the phone.
It is on by default.

- **What it contacts.** While it is on, Bridgey keeps a connection to `connect.roundrobin.in`, which
  helps your devices find each other. When they cannot reach each other on the same Wi-Fi (or a
  private network such as Tailscale, or directly over the internet), the traffic goes through a
  relay: Cloudflare's, or one of Round Robin's own when that is not available.
- **What the relay sees.** Only encrypted data: your devices' public addresses, and the timing and
  size of the traffic. Never device names, content or file names.
- **Turn it off.** Settings > Devices > Connect away from home, on the phone or the Mac (Settings > Away from home on a PC). With
  settings sync on, your other devices turn it off too. Once you turn it off it stays off, including
  after updates. Same Wi-Fi keeps working either way.

Already use Tailscale? Bridgey can use that private network too. Its setup helper, in **Pair a new device**,
opens the official Tailscale app and explains how to connect both devices; it
does not add another VPN engine or Tailscale login to Bridgey. See
[Connect Bridgey through Tailscale](tailscale-setup.md) for setup, device discovery
and pairing. This method is independent of the Bridgey service switch above.

## Update channels and updates

Bridgey updates itself. Open **Settings > App > Updates** on the phone or the Mac, or **Settings > Updates** on a PC.

| Channel | For |
| --- | --- |
| **Stable** (default) | Tested releases. Best for most people. |
| **Beta** | New features before they reach Stable. |
| **Nightly** | Built from every change. Expect rough edges. |

Switching to a steadier channel never downgrades; it waits for that channel's next newer build.
The apps check daily, and **Check now** checks at once. An update installs when you tap **Install**
(the Mac shows each step with **Install**, **Later** and **Skip**), when you use **Update all** on a
paired device, or by itself with **Update all devices automatically** (below). On Android 12 and later an update you started usually finishes without a second tap;
when Android still wants one, Bridgey shows "Tap to finish updating Bridgey".
On Android the download must match its published checksum and be signed with the same certificate as the
installed app. On the Mac the update must carry a valid EdDSA signature. Details are in
[the edition notes](rr-edition.md#channels-and-feeds).

### Update all

When one of your devices has an update, **Update all** appears on the phone's home screen and in the
Mac's menu-bar panel, and in **Settings > App > Updates** on both. It updates every device connected to the
one you are using: on the phone, all connected Macs and the phone; on a Mac, its connected phones and
that Mac, plus any Mac it is paired with (Macs can pair with each other on the same Wi-Fi, or over your
tailnet). A Mac reached only through another device is not included; start Update all on the phone to
reach every Mac it is connected to.

1. Tap **Update all**. The preview lists each device with its version now and after, and its channel.
   Devices it skips are listed with the reason, for example not connected, or "Update this one by
   hand" for a device without this feature.
2. Confirm. The other devices update and restart on their own. The device you are using goes last,
   after a 10-second countdown; choose **Later** to restart it when you are ready.
3. Watch each device's progress. A device that fails shows **Retry**. "Waiting for you on OnePlus 11"
   means the phone wants a tap: open the notification on the phone.

Each device stays on its own channel and only installs its own signed update. If a device starts again
on its old version, Bridgey says "Update didn't apply" and does not try that version again by itself.
To stop other devices from starting updates on one device, turn off **Let paired devices start updates
on this device** in its Settings > App > Updates (More options).

### Update all devices automatically

With **Update all devices automatically** on (Settings > App > Updates; on by default for Beta and Nightly,
off for Stable), a new version reaches every connected device without a tap. Your devices check every
30 minutes on Beta and Nightly (every 6 hours on Stable) and when they wake up. When one finds a new
version, the other connected devices update first and it restarts last.

- It waits while you are on a call, sharing your screen, using remote control, sending or receiving
  files, downloading from Phone files, or in setup or pairing, on any of your connected devices, and
  looks again every few minutes.
- A short notice says what is updating. Bridgey restarts after 60 seconds; choose **Later** to put it
  off for an hour. After three Laters it waits until you step away (the Mac idle or locked, or the
  phone's screen off while it charges).
- A device updated this way says "Started automatically by" the device that started it, and the
  activity stream lists what happened, for example "Updated automatically to 1.0 Beta 2"
  or "Waiting: call in progress".
- Settings > App > Updates shows what it is doing now and how the last automatic update went.
- With settings sync on, turning it on or off on one device does the same on your other devices.

On a Mac you can also start it from Terminal: `"/Applications/Bridgey by Round Robin.app/Contents/MacOS/BridgeyMac" --update-all`
checks now, updates the connected phones and then the Mac, and prints what it did.

## Permissions

Bridgey asks for each optional permission only when a feature needs it.

On the phone, **Settings > Privacy > Permissions** lists every optional permission with its state
(allowed or not) and a **Manage** button that opens the right Android screen. The first time a
feature needs a permission, Bridgey explains why and what stops working without it. If you decline,
only that feature stays off.

If you do not see this screen, you are running a build from before it was added; update first.

What the optional permissions are for:

| Permission | Used for |
| --- | --- |
| Notifications (Android 13+) | The connection notification, transfer progress and Send copied item |
| Notification access | Forwarding phone notifications; reading code messages; the notification history on the phone |
| SMS | Text messages: your conversations on the Mac and sending replies (only if you turn it on) |
| Contacts | Text messages and the Calls window: names instead of numbers, and finding a contact |
| Phone | Call status and Answer, Decline, Hang Up (only if you turn on Calls); choosing the SIM for Text messages on a dual-SIM phone |
| Call history | Recent calls in the Calls window (only if you turn it on) |
| Camera | Taking a photo when another device asks for one, after you tap |
| Do Not Disturb access | Following a Mac's Focus (only if you turn it on) |
| Bridgey control (Accessibility) | Letting a device you allow tap and type on the phone while it sees the screen |
| Photos and videos | Choosing files to send, letting your other devices browse them, and sending the last screenshot or recording (needs all of them) |
| Battery optimisation | Staying connected while the phone sleeps |
| Install unknown apps | Installing Bridgey's own updates |
| Companion link (Bluetooth dialog) | Android 15+ code access |
| Logs (ADB only) | The optional "Background clipboard (advanced)" in the developer menu |

On the Mac: Local network (always), Notifications (for phone alerts), Bluetooth (linking for
codes), Accessibility (remote control, Lock from the phone, pasting from Clipboard History), Screen Recording
(showing this Mac's screen on a device you allow), system audio (muting a player during calls) and Automation (Music or
Spotify, and the browser tab you send). Bridgey does not ask for location or the microphone on either.

## Reset local data

On the phone, open **Settings > Privacy > Reset Bridgey on this device**. There are two choices.
Each asks you to confirm and lists what it will delete. In short:

- **Reset settings:** your preferences, back to defaults. The notification history is off again, and what it
  kept is deleted. Pairings and activity stay.
- **Erase everything:** settings, activity, histories, logs, caches and the trust records. You must pair again.

To delete only activity or logs, use the **Clear** buttons in Settings > Privacy. Android's own App info page clears caches.

Each choice's confirmation screen is the source of truth for what it deletes. If you do not see this
screen, you are running a build from before it was added. The Mac has its own **Clear** buttons in
Settings > Privacy (Activity, Logging). Resetting one device does not change the other.

## Developer menu on the phone

Tap **Settings > App > About > Version** five times to show **Developer and experimental** at the end of the App page. It
holds the transfer and performance tests, **Background clipboard (advanced)**, **Keep Wi-Fi awake** (Android 13 and older),
**Reset away-from-home identity** and, under More options, what the diagnostics log records. **Hide** puts the menu away
and changes nothing in it.

## Uninstall

1. On each device, **Forget** the other, so no stale trust record is left.
2. **Android:** uninstall Bridgey RR from Android's app settings. If you linked the phone for codes,
   also remove the link in Android's companion-device settings.
3. **Mac:** quit Bridgey, move **Bridgey by Round Robin** from Applications to the Bin. Then, if you want
   the data gone, delete `~/Library/Application Support/in.roundrobin.bridgey` (pairing keys, activity,
   diagnostics, models) and `~/Library/Caches/in.roundrobin.bridgey`.

Files you received stay in `Download/Bridgey` and `Downloads/Bridgey`.

## Troubleshooting

**The devices do not find each other.** Check both are on the same Wi-Fi. Some guest or office
networks block devices from seeing each other. On the Mac, check System Settings > Privacy &
Security > Local Network allows Bridgey. Press **Look for devices again** (the refresh button on the phone's home screen, or in the Mac panel), or
**Retry now** on a paired device. Check the original Bridgey is not running on the Mac.

**It disconnects overnight or when the phone sleeps.** Allow Bridgey to stay connected: Settings >
App > General > "Stay connected while the phone sleeps". Many phones add their own limit; see
[compatibility](compatibility.md#phone-makers-and-skins). On OnePlus, open App info > Battery usage and
allow background activity.

**Notification access will not turn on (Android 13 and later).** An app installed from a file or a
browser is blocked from this switch until you allow restricted settings. Setup shows the steps when it
sees this; you can also do them yourself: Settings > Apps > Bridgey, tap the three dots at the top right,
tap **Allow restricted settings**, then turn on notification access again. On some phones the three
dots appear only after Android has blocked the switch once, so tap **Allow** in Bridgey first.

**Phone notifications do not appear on the Mac.** Check Notification forwarding is on, Bridgey has
notification access on the phone ("Needs notification access" means it does not), the app is chosen
under Notification apps, and the Mac allows Bridgey notifications.

**Copying on the phone does not reach the Mac.** This is Android's limit. Open Bridgey, or tap **Send
copied item**.

**No code appears for a text message.** Check Codes from messages is on at the Mac, the code model is
downloaded (or Cloud chosen), and on Android 15 and later that the phone shows **Code access: allowed**.
If it says hidden by Android or not linked, link the phone.

**Remote control says Accessibility is needed.** Allow Bridgey in System Settings > Privacy & Security >
Accessibility. After an update you may need to switch it off and on again in that list.

**Something else is wrong.** Export [diagnostics](diagnostics.md) from both devices, then open an issue at
[github.com/round-robin-solutions/bridgey/issues](https://github.com/round-robin-solutions/bridgey/issues).
Do not paste private content into the issue.
