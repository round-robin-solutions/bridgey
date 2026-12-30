# Changelog

Bridgey by Round Robin releases, newest first. Nightly builds are not listed. From 1.0 the edition has its own version numbers. Before that, versions followed the upstream Bridgey roadmap milestone a release contained, with -rr.N for Round Robin.

## 1.1.1 (1.1.1), 30 December 2026

A security fix for Android and the Mac. Please update both.

### Android and Mac

- Forget now also ends a connection that is still being made. Pair a device again with the code if you want it back.
- Reset > Everything does the same for every device.

### Mac

- Bridgey needs macOS 13.3 or later. Our pages said 13.

## 1.1.1 Beta 1 (1.1.1-beta.1), 30 December 2026

A security fix for Android and the Mac. Please update both.

### Android and Mac

- Forget now also ends a connection that is still being made. Pair a device again with the code if you want it back.
- Reset > Everything does the same for every device.

### Mac

- Bridgey needs macOS 13.3 or later. Our pages said 13.

## 1.1 (1.1.0), 28 December 2026

### Android

- Send copied item now sends what you copied, to the computer you are using. This goes for the notification, the Quick Settings tile and the shortcut. The widget still sends to the device you set it up for.
- A small button beside it in the notification sends your last screenshot or screen recording.
- Clipboard history has its own button on Home: text and images from the last 7 days, with search and pins.
- Notification history keeps every app's notifications for 7 days, on this phone only. Tap the bell on Home to turn it on.
- Activity shows an alert once, however many computers got it. Tap a row to open it, swipe to delete it with Undo.
- Received files and links open from their own notification, and an APK opens Android's installer. A file that failed offers Retry.
- Android's share sheet lists your computers by name, and selected text can go to a device too. Files for a computer that is away can wait for it, for up to 24 hours.
- Send files to a server. It needs a `bridgey` command newer than 0.3.0.
- Files sent together share one card with one Cancel.
- Remote control has Copy and Paste keys and carries on when you turn the phone. A Mac's screen can be zoomed and fills the phone on its side.
- Take a photo for a computer: check it, retake it, then send.
- Start calls on speaker is a new switch in Calls, off until you turn it on.
- Quick setup also turns on files, links and Find device. With files on, your paired computers can browse the phone; Settings > Sharing > Files turns that off.
- Fewer settings. Where you had chosen to share less, that stays. The phone now always skips hidden files in folders, and asks when a folder already exists.
- Smart notification routing is always on. If you had turned it off, alerts now sound on one device and the others get them quietly.

### Mac

- A new menu bar panel, with Messages, Calls, Clipboard, Transfers and Tray in one row. Click a device for Ping, Find, its screen and its files.
- An optional Wide layout with two columns: Settings > App > General > More options > Panel layout.
- A media card for all your devices: play, skip, seek and volume. Turn on Media controls on the Mac to see it.
- Menus are Bridgey's own, in every window.
- Clipboard history has its own window: 7 days of text and images moved between your devices, with search, pins and paste with Return.
- Alerts have Dismiss and a menu, and swipe away with two fingers. From the menu, mute an app on this Mac or stop the phone forwarding it.
- Disconnect keeps a device off until you press Connect.
- Files for a device that is away wait up to 24 hours and go when it is back. Drag files out of Transfers, the Tray and the panel.
- Messages keeps your conversation and draft when the phone drops out. Links and numbers can be clicked, and pictures open.
- The call card names the phone and says when it did not respond. Recent calls update by themselves.
- Phone files has search and New Folder, takes dropped files anywhere, and stays open when the phone is away.
- The phone's screen window stays when sharing ends, with Show again. Drop files on it, or save a screenshot.
- Click an alert to read it in full. A reply that could not be sent comes back with its text.
- Find my Mac rings at full volume, even when the Mac is muted, and stops after a minute.
- Setup starts with a QR code for the phone app. Record shortcuts by pressing the keys, and rename a paired device.

### Windows and Linux

- They install properly now: a setup program on Windows, and .deb and .rpm packages on Linux. If you have 1.0, download 1.1 once; after that it updates itself.
- Windows sends whole folders. Drop one on Bridgey, use Send to, or choose Send folder on a device.

### All devices

- With Media controls on at both ends, your own Macs show the title of what plays on your phone and can control it. Apps that are off in Notification apps are left out. Turn off Media controls on the phone to stop it.
- Lots of files go faster: up to 4 travel at once between devices on this version.
- Bridgey says device, computer or server where it used to say phone or Mac, on every app. The `bridgey` command follows in its next release.
- A device that wants to pair, or a file that did not go through, tells you with a notification on the phone and the Mac.
- Computers and servers are no longer drawn as phones.

## 1.1 Beta 3 (1.1.0-beta.3), 28 December 2026

### Android

- Send copied item now sends what you copied, to the computer you are using. This goes for the notification, the Quick Settings tile and the shortcut. The widget still sends to the device you set it up for.
- A small button beside it in the notification sends your last screenshot or screen recording.
- Clipboard history has its own button on Home: text and images from the last 7 days, with search and pins.
- Notification history keeps every app's notifications for 7 days, on this phone only. Tap the bell on Home to turn it on.
- Activity shows an alert once, however many computers got it. Tap a row to open it, swipe to delete it with Undo.
- Received files and links open from their own notification, and an APK opens Android's installer. A file that failed offers Retry.
- Android's share sheet lists your computers by name, and selected text can go to a device too. Files for a computer that is away can wait for it, for up to 24 hours.
- Send files to a server. It needs a `bridgey` command newer than 0.3.0.
- Files sent together share one card with one Cancel.
- Remote control has Copy and Paste keys and carries on when you turn the phone. A Mac's screen can be zoomed and fills the phone on its side.
- Take a photo for a computer: check it, retake it, then send.
- Start calls on speaker is a new switch in Calls, off until you turn it on.
- Quick setup also turns on files, links and Find device. With files on, your paired computers can browse the phone; Settings > Sharing > Files turns that off.
- Fewer settings. Where you had chosen to share less, that stays. The phone now always skips hidden files in folders, and asks when a folder already exists.
- Smart notification routing is always on. If you had turned it off, alerts now sound on one device and the others get them quietly.

### Mac

- A new menu bar panel, with Messages, Calls, Clipboard, Transfers and Tray in one row. Click a device for Ping, Find, its screen and its files.
- An optional Wide layout with two columns: Settings > App > General > More options > Panel layout.
- A media card for all your devices: play, skip, seek and volume. Turn on Media controls on the Mac to see it.
- Menus are Bridgey's own, in every window.
- Disconnect keeps a device off until you press Connect.
- Files for a device that is away wait up to 24 hours and go when it is back. Drag files out of Transfers, the Tray and the panel.
- Messages keeps your conversation and draft when the phone drops out. Links and numbers can be clicked, and pictures open.
- The call card names the phone and says when it did not respond. Recent calls update by themselves.
- Phone files has search and New Folder, takes dropped files anywhere, and stays open when the phone is away.
- The phone's screen window stays when sharing ends, with Show again. Drop files on it, or save a screenshot.
- Click an alert to read it in full. A reply that could not be sent comes back with its text.
- Find my Mac rings at full volume, even when the Mac is muted, and stops after a minute.
- Setup starts with a QR code for the phone app. Record shortcuts by pressing the keys, and rename a paired device.

### All devices

- With Media controls on at both ends, your own Macs show the title of what plays on your phone and can control it. Apps that are off in Notification apps are left out. Turn off Media controls on the phone to stop it.
- Bridgey says device, computer or server where it used to say phone or Mac, on every app. The `bridgey` command follows in its next release.
- A device that wants to pair, or a file that did not go through, tells you with a notification on the phone and the Mac.
- Computers and servers are no longer drawn as phones.

## 1.1 Beta 2 (1.1.0-beta.2), 21 December 2026

- Alerts on the Mac have Dismiss and a ⋯ menu, and swipe away with two fingers. From the menu, mute an app on this Mac or stop the phone forwarding it at all. Muted apps are listed in Settings > Notifications.
- Clipboard has its own window, Clipboard History in the panel footer. It keeps 7 days of text and images moved between your devices, with search, pins and paste with Return.

## 1.1 Beta 1 (1.1.0-beta.1), 13 December 2026

- Windows and Linux install properly now: a setup program on Windows, and .deb and .rpm packages on Linux. On 1.0, download this version once; after that it updates itself.
- Windows sends whole folders. Drop one on Bridgey, use Send to, or choose Send folder on a device.
- Lots of files go faster: up to 4 travel at once between devices on this version.

## 1.0 (1.0.0), 6 December 2026

- Files move fast and pick up where they stopped, up to 256 GB each.
- Connect away from home, through Cloudflare or our own relay.
- See and control your Mac and your phone from each other, without asking on your own devices. The device being viewed always shows who is connected, with Stop.
- Mac and Windows show your phone's messages, calls and files. iPhone and iPad can view and control your screens. Bridgey now runs on Linux.
- Settings sit in six groups, with search.
- Reviewed for security, accessibility and Russian. The protocol is fixed for 1.0, so future versions keep working with this one.

## 1.0 Beta 19 (1.0.0-beta.19), 2 December 2026

- Send single files up to 256 GB, such as 4K films, when both devices have this version. Older versions still take up to 10 GB.
- A file that is too large now says so, with the limit, instead of "The file could not be read". A file that is still changing, for example one still downloading, says to try again when it has finished.

## 1.0 Beta 18 (1.0.0-beta.18), 29 November 2026

- Linux: Bridgey for Linux, as an AppImage for x86_64 and Arm. Pair with your phone, share the clipboard and files, see phone notifications with Reply and Copy code, and ring or find your devices. It updates itself like the other apps. Needs a recent desktop (glibc 2.39 or later, for example Ubuntu 24.04).

## 1.0 Beta 17 (1.0.0-beta.17), 29 November 2026

- Android: a file the other device cancels stays cancelled. It no longer shows as running or starts again after a reconnect.
- Android: files that arrive in a burst share one "files received" notification, and Bridgey's notifications never go faster than Android allows.

## 1.0 Beta 16 (1.0.0-beta.16), 28 November 2026

- Android keeps every notification update: Bridgey no longer updates its notifications faster than Android allows, so the connection notification and transfer progress always show the latest state. Calls, codes and prompts still appear at once, and a finished transfer always shows how it ended.

## 1.0 Beta 15 (1.0.0-beta.15), 28 November 2026

- Android 16: reinstalling Bridgey no longer crashes it once at start. For the first 10 minutes after a fresh install, the connection notification uses standard buttons, then its full-width buttons return. Updates are unaffected.

## 1.0 Beta 14 (1.0.0-beta.14), 27 November 2026

- Windows: read and answer your phone's text messages, with unread first, pictures and a choice of SIM. Turn on Text messages in Settings.
- Windows: a Calls window with a keypad, recent calls and contacts, WhatsApp voice and video, and a call card with Answer, Decline and Hang up. Turn on Calls in Settings.
- Windows: browse your phone's folders and photos, download files and whole folders, and add files from this PC.
- Windows: see your phone's screen in a window and control it with the mouse and keyboard. Turn on Show phone screens in Settings.

## 1.0 Beta 13 (1.0.0-beta.13), 27 November 2026

- The phone keeps at most 8 received-file notifications, so after many files Android no longer blocks Bridgey's other notifications, such as pairing codes, calls and control requests. Received files stay in Download/Bridgey and in Activity.

## 1.0 Beta 12 (1.0.0-beta.12), 27 November 2026

- Bridgey works better with VoiceOver, TalkBack and the keyboard: every switch in Mac Settings can be reached with Tab and turned with Space, switches say whether they're on, and devices are read once.
- Large text no longer cuts words or buttons on the phone, and Russian words break with a hyphen.
- Text fields on the phone have a clearer border.
- Progress, transfer results and status messages now appear in Russian when the app is set to Russian.

## 1.0 Beta 11 (1.0.0-beta.11), 26 November 2026

- Settings are easier to find: six groups (Devices, Sharing, Phone, Control, Privacy and App) replace the long list. Each feature has one card with its main switch, the settings you use most and your devices as chips; the rest sits under More options, and search still takes you to the exact row.

## 1.0 Beta 10 (1.0.0-beta.10), 26 November 2026

- Your own devices can now see and control each other's screens without asking. Unattended access is on by default in Settings > Remote control, and you can set any device to Off, Ask each time or Allow without asking. Servers and agents never get it. The device being viewed always shows who is connected, with Stop.
- A Mac can view your phone without Android's prompt, at about 3 frames a second; tap Use video in the notification for full video. The phone needs Share screen with Macs and Bridgey control turned on.

## 1.0 Beta 9 (1.0.0-beta.9), 26 November 2026

- A device controlling your Mac can no longer click Allow on the screen sharing prompt or raise its own access in Settings.
- A resumed file can no longer be redirected to another place on your disk.
- On Windows, received files are marked as downloaded from the internet, and Open shows programs and scripts in File Explorer instead of running them. Other accounts on the same PC can no longer reach Bridgey's browser connection.
- Speed tests started from another device need Files turned on, and only a few run each hour.
- Away from home, Bridgey moves to another relay by itself when one stops working.

## 1.0 Beta 8 (1.0.0-beta.8), 26 November 2026

- Settings search finds everything added lately and lands on the right row, even ones a switch hides; on the phone, going back keeps your search.
- Lists drop the small capitals in their headings.

## 1.0 Beta 7 (1.0.0-beta.7), 26 November 2026

- Send the page you're on, or any link, from Chrome, Edge, Firefox, Brave or Arc to one of your devices: from the toolbar, the right-click menu or Alt+Shift+S. Turn on Browser extensions in Bridgey's Settings, then add the extension from this release's files.

## 1.0 Beta 6 (1.0.0-beta.6), 25 November 2026

- Control your phone from the Mac while you view its screen: tap, type, scroll, and use Back, Home and Recents. It needs Bridgey's accessibility service turned on in Android settings, and a grant on the phone for that Mac, which is off until you choose Ask each time or Allow without asking. The phone shows when a Mac is controlling it, with Stop.

## 1.0 Beta 5 (1.0.0-beta.5), 25 November 2026

- See your Mac's screen on your phone, and control it from there. It's off until you turn it on for a phone in the Mac's Settings, choosing Ask each time or Allow without asking. The Mac shows who is viewing, with Stop.
- After a Mac restarts, it goes straight back to Wi-Fi with your other devices.

## 1.0 Beta 4 (1.0.0-beta.4), 25 November 2026

- An interrupted transfer now picks up where it stopped instead of starting again, and Bridgey sends it again by itself when the device reconnects. Turn this off in Settings > Files.
- Transfers on the Mac stay fast however long your transfer history gets.
- Receiving many files at once on the Mac shows them in Finder once, instead of bringing Finder forward for each file.

## 1.0 Beta 3 (1.0.0-beta.3), 24 November 2026

- A new Transfers window on the Mac: what's moving now, with speed, time left and how your devices are connected, plus your history in the same place.
- Photos and videos show as thumbnails. Filter by type or device, search, and press Space to preview.
- Send files from the window, or drop them on it. Failed transfers have Retry.

## 1.0 Beta 2 (1.0.0-beta.2), 24 November 2026

- On the same Wi-Fi your devices now connect directly, so files and clipboard move at your network's full speed. Before, they often went through the away-from-home connection even at home.
- Pasting between Macs no longer gets stuck on "Pasting from…". If something is still on its way, the paste waits a few seconds and then asks you to paste again in a moment, instead of freezing the app.
- Switching connections no longer stops a transfer or a paste.
- Away from home, Bridgey now relays through Cloudflare, and the connection is faster.
- Windows is in the beta for the first time, for x64 and Arm64.

## 1.0 Beta 1 (1.0.0-beta.1), 15 November 2026

Bridgey by Round Robin now has its own version numbers, starting at 1.0. Betas are 1.0.0-beta.N; Stable comes later.

Also: a CHANGELOG, a shorter version label in the apps, and an updated README.

## 0.11.0-rr.1 Beta 3, 15 November 2026

- Calls window on the Mac: dial, search your phone's contacts, see recent calls, choose the SIM and start a phone or WhatsApp call through your phone. Call audio stays on the phone.
- Off until you turn it on in Settings > Calls on both devices. Each Mac needs your permission on the phone, and Ask on this phone first makes every call wait for your tap.

## 0.11.0-rr.1 Beta 2, 15 November 2026

- Clicking the menu bar icon closes the panel again on macOS 27.

## 0.11.0-rr.1 Beta 1, 15 November 2026

- Calls quieten your media: music and videos on your allowed devices pause (or mute) when a call starts, and come back after the last call.
- Alerts go to the Mac you're using; your other Macs get them quietly. Attach and screen sharing let you choose the device.
- Phone files: Copy or Download Optimised or Original (⌘C optimised, ⌥⌘C original). Pick the default in Settings > Files.
- The menu bar panel drops in from the icon; turn the motion off in Settings > General.
- File selection with Shift-click, ⌘-click and ⌘A, plus fixes to the send preview and the drop toast.

## 0.10.0-rr.1 Beta 27, 11 November 2026

- Send to device from the phone's share sheet goes to the device you're using, with a moment to cancel or pick another. When I share can be set to Always ask.
- Links from other devices open right away unless you turn that off.
- Local agents on a Mac can read new message codes for a few minutes if you allow it in Settings > Notifications. Off by default.

## 0.10.0-rr.1 Beta 26, 7 November 2026

- Trusted servers get only the permissions you choose, for as long as you choose, including a separate Read your notifications permission (off by default).
- Revoking or expiring a permission stops anything still waiting to be delivered.
- Menu panel and Settings improvements, Tailscale setup help, and actions for copied links, phone numbers and email addresses.

## 0.10.0-rr.1 Beta 25, 6 November 2026

- Messages loads conversations straight from your connected phone.
- Stalled file transfers no longer hold up updates.

## 0.10.0-rr.1 Beta 23, 4 November 2026

- Search in Settings on both apps. It understands everyday words ("otp" finds Codes), forgives typos and works in Russian.

## 0.10.0-rr.1 Beta 22, 4 November 2026

- Codes when no Mac is awake: a server you allow can find them, or the phone can use the cloud for text messages only.
- Pair over your tailnet without sharing a Wi-Fi network. Devices paired this way start with everything off.

## 0.10.0-rr.1 Beta 21, 4 November 2026

- Agent devices: pair a server's `bridgey` command with your phone. Each permission starts off and can be time-limited, with an Activity tab for everything it did.

## 0.10.0-rr.1 Beta 20, 3 November 2026

- The Quick Settings tile, Device Controls and the widget send what you copied again.
- Clicking the menu bar icon closes the open panel.

## 0.10.0-rr.1 Beta 19, 1 November 2026

- Fixes from real devices: two Macs pairing at once, stuck reconnects and repeated "Paired with" rows.
- One copy sent to several devices shows as one activity row.
- Let Bridgey handle copy and paste turns Apple Handoff off on this Mac, and puts it back as it was.
- Media controls follow whatever is playing on the Mac.

## 0.10.0-rr.1 Beta 18, 31 October 2026

- Codes from email: Gmail, Outlook, Proton Mail and Spark codes show on the Mac, read only on the Mac.
- The same code from text and email shows once, and the newest code is marked.

## 0.10.0-rr.1 Beta 17, 31 October 2026

- A Copy code card floats on the Mac for 60 seconds when a code arrives. It never takes focus and stays out of screen sharing.

## 0.10.0-rr.1 Beta 16, 31 October 2026

- Connect away from home switches to the relay in about half a second and reconnects in under 2 seconds.

## 0.10.0-rr.1 Beta 15, 30 October 2026

- Much faster file transfers and Phone files downloads.
- Developer menu: tap the version in About five times.

## 0.10.0-rr.1 Beta 14, 30 October 2026

- Update all devices automatically: new builds install on every device, this one last, waiting during calls and transfers. On by default for Beta and Nightly.
- Connect away from home is on by default.

## 0.10.0-rr.1 Beta 13, 30 October 2026

- Connect away from home: phone and Mac stay connected on different networks through an encrypted relay that cannot read your data.

## 0.10.0-rr.1 Beta 12, 29 October 2026

- Settings sync: a switch changed on one device changes on your others. Permissions are never granted remotely.

## 0.10.0-rr.1 Beta 11, 29 October 2026

- Safer pairing: the code can't be forced to match, and a device accepts pairing only while you allow it.
- Security fixes from the 0.10 review. New pairings need 0.10 or newer on both devices.

## 0.10.0-rr.1 Beta 10, 28 October 2026

- Mac windows and the call card always close properly.

## 0.10.0-rr.1 Beta 9, 28 October 2026

- Messages on the Mac: unread first, pin, mute, archive, search and per-message actions.

## 0.10.0-rr.1 Beta 8, 28 October 2026

- Phone files on the Mac rebuilt: faster thumbnails, a built-in viewer and photos grouped by day.

## 0.10.0-rr.1 Beta 7, 27 October 2026

- Phone files thumbnails load again.
- Devices that are away say "Not nearby" instead of reconnecting forever, and are tried less often.

## 0.10.0-rr.1 Beta 6, 27 October 2026

- Text messages on the Mac: reply from the notification and a Messages window. Off until you turn it on.
- See your phone's screen on the Mac (view only).

## 0.10.0-rr.1 Beta 5, 27 October 2026

- Phone files photos show as a clean square grid again.

## 0.10.0-rr.1 Beta 4, 27 October 2026

- Update all: one button updates every connected device, this one last. Android 12 and later install without a tap.

## 0.10.0-rr.1 Beta 3, 27 October 2026

- New installs start with every feature off; setup turns on what you choose. Updates keep your settings.

## 0.10.0-rr.1 Beta 2, 27 October 2026

- Setup asks plain questions and only asks for permissions an answer needs.

## 0.10.0-rr.1 Beta 1, 27 October 2026

- Fixes the Android startup crash in 0.9 Beta 1.

## 0.9.0-rr.1 Beta 1, 27 October 2026

- Mac actions from the phone, Device Controls, a widget and a Lock Mac tile.
- Open on Mac, send the browser tab to the phone, Shortcuts actions, battery alerts, Focus sync and taking a photo with the phone.

## 0.8.0-rr.1 Beta 1, 27 October 2026

- Files: browse phone photos and folders on the Mac, send without system pickers, drop on the menu bar icon, resize or compress before sending, and a transfer history.
- First-run setup, a Permissions page, Reset and What's new after updates.

## 0.6.0-rr.1 Beta 13, 26 October 2026

- Codes from text messages show on the Mac with Copy code. Off by default.

## 0.6.0-rr.1 Beta 12, 26 October 2026

- Phone Settings split into pages with live summaries.

## 0.6.0-rr.1 Beta 11, 26 October 2026

- Calls stay on the Mac until they end; clearer update status; Send copied item sends a recent screenshot.

## 0.6.0-rr.1 Beta 10, 26 October 2026

- Send several files and whole folders from the Mac, with merge or replace choices and resume.

## 0.6.0-rr.1 Beta 9, 26 October 2026

- Control the Mac from the phone: touchpad, keyboard and slides. Off by default.

## 0.6.0-rr.1 Beta 8, 26 October 2026

- Reconnects by itself after sleep or a Wi-Fi change.
- Mac updates show inside Bridgey, and updates stop asking for the Keychain password.

## 0.6.0-rr.1 Beta 7, 26 October 2026

- A performance test for file checks, under About.

## 0.6.0-rr.1 Beta 6, 25 October 2026

- The phone stays connected to several Macs at once.

## 0.6.0-rr.1 Beta 5, 25 October 2026

- Copy images, videos, several files and long text on one device and paste on the other.

## 0.6.0-rr.1 Beta 4, 25 October 2026

- Automatic clipboard, and the Stream design on the Mac.

## 0.6.0-rr.1 Beta 3, 25 October 2026

- New app icon in Round Robin's colours.

## 0.6.0-rr.1 Beta 2, 25 October 2026

- The Stream design on Android: device rings, an activity timeline and redesigned Settings.

## 0.6.0-rr.1 Beta 1, 25 October 2026

- First beta of Bridgey by Round Robin: a separate app with in-app updates on Stable, Beta and Nightly. Built on Bridgey by Semyon Mikhailov (MIT).

## 0.6.0-rc.2-rr.1, 25 October 2026

- Test build: upstream 0.6.0-rc.2 with the call and notification fixes sent upstream.
