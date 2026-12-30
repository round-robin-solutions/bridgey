# User guide

Bridgey by Round Robin connects your Android phone, Macs, Windows PCs, Linux computers and servers. They talk over your
own Wi-Fi, and away from home through Round Robin's connect service, which is on by default
([how it works](#connect-away-from-home)). It works without an account; [one is optional](#account). The iPhone and iPad app is
not published yet.

Contents: [what works where](#what-works-where), [install](#install), [pair](#pair-two-devices),
[clipboard and files](#send-the-clipboard-and-files), [browser](#send-from-your-browser), [notifications](#notifications),
[calls](#calls), [codes from messages](#codes-from-messages), [text messages](#text-messages),
[remote control and screens](#remote-control), [media](#media-on-all-your-devices),
[connect away from home](#connect-away-from-home), [account](#account), [updates](#update-channels-and-updates),
[the same settings on every device](#the-same-settings-on-every-device), [permissions](#permissions),
[reset](#reset-local-data), [uninstall](#uninstall), [troubleshooting](#troubleshooting).

## What works where

This is what each computer can do with your phone in version 1.2.

| Feature | Mac | Windows | Linux |
| --- | --- | --- | --- |
| Copy text on one, paste on the other | Yes | Yes | Yes |
| Copied images and files on the clipboard | Yes | No | Sent as files |
| Send and receive files | Yes | Yes | Yes |
| Send and receive folders | Yes | Yes | Yes |
| Phone notifications, with reply | Yes | Yes | Yes |
| [Codes from messages](#codes-from-messages) | Yes | Yes | Limited on Android 15 and later |
| [Codes from your email accounts](#codes-from-your-email-accounts) | Yes | No | No |
| Text messages | Yes | Yes | Yes |
| Calls through the phone | Yes | Yes | Yes |
| [Contacts and call history with the phone away](#calls) | Yes | Yes | Yes |
| Browse the phone's files and photos | Yes | Yes | Yes |
| See and control the phone's screen | Yes | Yes | Yes |
| See and control the computer from the phone | Yes | No | No |
| Control what plays on the computer from the phone | Yes | Yes | Yes |
| See and control what plays on the phone | Yes | No | No |
| Links, battery, Find device and Ping | Yes | Yes | Yes |
| [Guests](#pair-with-a-guest) | Yes | Yes | Yes |
| [Browser extension](#send-from-your-browser) | Yes | Yes | No |
| Clipboard history | Yes | No | No |
| [Update all](#update-all) | Yes | No | No |
| [The same settings on every device](#the-same-settings-on-every-device) | Yes | Yes | Yes |
| [Pair by invite](#pair-a-device-that-is-somewhere-else) | Yes | Yes | Yes |
| [Account and Continue with Tailscale](#account) | Yes | Yes | Yes |

The phone has its own clipboard history and notification history. Which phones and computers Bridgey has been tried on is in
[compatibility](compatibility.md).

## Install

Full steps for each system, checksums and uninstalling are in [Install Bridgey](install.md). The apps come from the
[latest release](https://github.com/round-robin-solutions/bridgey/releases/latest).

### Android

Download the file ending in `-Android.apk` on the phone and open it. Bridgey needs Android 8.0 or later.

#### Android with Obtainium

[Obtainium](https://obtainium.imranr.dev) keeps the app updated from the same releases. With it installed, open a link on
the phone:

<!-- obtainium:start markdown -->
[Stable](https://apps.obtainium.imranr.dev/redirect?r=obtainium%3A%2F%2Fapp%2F%257B%2522id%2522%253A%2522in.roundrobin.bridgey%2522%252C%2522url%2522%253A%2522https%253A%252F%252Fgithub.com%252Fround-robin-solutions%252Fbridgey%2522%252C%2522author%2522%253A%2522Round%2520Robin%2522%252C%2522name%2522%253A%2522Bridgey%2520by%2520Round%2520Robin%2522%252C%2522additionalSettings%2522%253A%2522%257B%255C%2522includePrereleases%255C%2522%253Afalse%257D%2522%257D) | [Beta](https://apps.obtainium.imranr.dev/redirect?r=obtainium%3A%2F%2Fapp%2F%257B%2522id%2522%253A%2522in.roundrobin.bridgey%2522%252C%2522url%2522%253A%2522https%253A%252F%252Fgithub.com%252Fround-robin-solutions%252Fbridgey%2522%252C%2522author%2522%253A%2522Round%2520Robin%2522%252C%2522name%2522%253A%2522Bridgey%2520by%2520Round%2520Robin%2522%252C%2522additionalSettings%2522%253A%2522%257B%255C%2522includePrereleases%255C%2522%253Atrue%252C%255C%2522filterReleaseTitlesByRegEx%255C%2522%253A%255C%2522%255B0-9%255D%252B%255B.%255D%255B0-9%255D%252B%255B.%255D%255B0-9%255D%252B%28-rr%255B.%255D%255B0-9%255D%252B%29%253F%28-beta%255B.%255D%255B0-9%255D%252B%29%253F%2524%255C%2522%257D%2522%257D)
<!-- obtainium:end -->

### Mac

Run `brew install --cask round-robin-solutions/tap/bridgey-rr`, or use the file ending in `-macOS.dmg`. The DMG needs
[an extra step the first time](install.md#with-the-dmg), because the app is not notarised by Apple. Bridgey needs macOS 13
or later and a Mac with Apple silicon.

### Windows and Linux

Windows has a [setup file](install.md#windows) and Linux has [.deb and .rpm packages](install.md#linux).

### First-time setup

Setup offers **Get started quickly** and **Advanced setup** on the phone and the Mac. The quick way turns on the clipboard
when you tap or click Send, files, links, Find device and the phone's notifications. Everything else in this guide stays off
until you turn it on, apart from Connect away from home. You can go through setup again from
**Settings > App > General > More options**.

On Windows and Linux there is no choice to make. The clipboard, files, links, notifications, battery, Find device and Ping
start on. Automatic clipboard, codes, messages, calls and media controls start off.

## Pair two devices

Keep both on the same Wi-Fi and open Bridgey on both.

1. On the phone, tap **Add** on the home screen, or open **Settings > Devices > Pair a new device**. On a Mac, click a
   nearby device in the menu bar panel. On Windows choose **Pair a device**, and on Linux **Pair a new device**.
2. Choose the other device. Either side can start. If it says to allow pairing, choose **Allow pairing** on the other device.
3. Both screens show a six-digit code. Choose **Codes match** on both only if the codes are the same. If they differ, cancel:
   someone else may be on the network.

After this the devices reconnect on their own. To stop trusting a device, open it and choose **Forget**. Do it on both sides.

### Pair with a guest

To let a friend's phone send you files for a while, pair as above and turn on **Pair as a guest** next to the code. Choose 1
hour, 4 hours or until midnight.

- A guest sends you files, links and text, and gets what you send. Nothing else works between you. It needs the same Wi-Fi.
- Each file asks first, and the phone has to be unlocked to accept one. **Accept all** takes the rest without asking, up to 2 GB a file, 200 files and 10 GB in all.
- The device shows the time left. **Extend 1 hour** and **End now** are on its page on the phone, in its menu or Settings on
  the Mac, and on its card on Windows and Linux.
- When the time is up the link ends and both devices forget each other. A file on its way has two more minutes. To send
  more, pair again.

Your friend's Bridgey shows the time left too. On version 1.1 or older it does not: it can send files and links, may give up
before you accept, and shows a device that went away once the time is up. Send again if that happens, or choose
**Accept all** first.

You can also pair over a private network such as [Tailscale](tailscale-setup.md), and a server with the
[bridgey command](agent-cli-setup.md).

To take a device off for a while, click it in the Mac's menu bar panel and choose **Disconnect**. It stays off, also after
Bridgey restarts, until you choose **Connect** there.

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

The round arrow at the top looks for devices again. The gear has Settings, Transfers and **Quit Bridgey**. For a wider panel
with two columns, set **Settings > App > General > More options > Panel layout** to **Wide**.

### The window on Windows and Linux

Bridgey opens as a window with your devices, what moved lately and a box to send text or a link. When you close it, Bridgey
keeps running: in the notification area on Windows, and in the tray on Linux where your desktop has one. Quit from that
icon's menu.

## Send the clipboard and files

### Clipboard

- **From a Mac:** copy on the Mac, then click the arrow in the panel or press Control-Option-C. To send every copy by
  itself, turn on **Automatic clipboard** in **Settings > Sharing > Clipboard**. If you chose what to set up yourself, it may
  be on already.
- **From Windows or Linux:** choose **Send clipboard** (Windows) or **Send copied item** (Linux) on the device or in the
  icon's menu. **Automatic clipboard** in Settings sends copied text by itself; it is off until you turn it on.
- **From the phone:** tap **Send copied item** in the Bridgey notification, or add the **Send copied item** tile to Quick
  Settings. With **Automatic clipboard** on, a copy also goes by itself while Bridgey is open. Android 10 and later do not
  let an app read the clipboard in the background, so it cannot always be automatic.
- **Images and files:** between the phone and Macs, copied images, videos and files move too. Up to 25 MB go as soon as you
  copy, larger ones when you paste. On the phone they are part of **Settings > Sharing > Clipboard**; the Mac has a **Copy
  images and files** switch there. If the phone's Clipboard card says "Text only", turn Clipboard off and on to include them.
- **Last screenshot or recording:** the small button beside **Send copied item** in the Bridgey notification sends the
  newest screenshot or screen recording on the phone, whichever is newer, to the computer you are using. A screenshot can be
  pasted on a Mac straight away; a recording goes as a file. The first tap asks for photos and videos: allow all of them,
  since Android never shows Bridgey a new screenshot when you choose only some. For the first 10 minutes after you install
  Bridgey the button is called **Last screenshot**.
- **Clipboard history:** the clipboard button at the top of the phone's home screen lists the text and images Bridgey sent or
  received in the last 7 days. Tap one to copy it again. The ⋯ menu, or a long press, has Send to, Share, Pin and Delete, and
  Open for a link. Pinned items stay until you unpin them. Passwords, codes and files are never kept. The Mac has the same kind
  of list: **Clipboard** in the menu bar panel. Bridgey does not encrypt this history; it relies on the phone's or Mac's own
  protection. To stop keeping clips, turn off **Keep new clips** in the list.

Anything marked sensitive, for example by a password manager, is not sent by itself.

The phone's connection notification can be swiped away on Android 14 and later. It stays away until a device connects or
disconnects. While nothing is connected it offers **Retry now**. **Turn off** leaves a "Bridgey is off" notification with
**Turn on**.

**Links:** a link sent to the phone, for example from the browser extension, arrives as its own notification. Tap it to open
the link, or use **Copy** or **Share**. On a computer, a link from another device opens in your browser. To make it wait for
you, turn off **Open links from other devices right away** (Mac) or **Open links right away** (Windows and Linux).

When you have copied a link, phone number or email address on the phone, the expanded notification can also offer **Open
link**, **Call** or **Email**. These work on the phone itself and send nothing. Call fills in the dialler for you to confirm,
and Email opens a draft.

### Files

- **From a Mac:** drop files on the panel, or choose **Send Files** behind the **+** of its send bar.
- **From Windows:** choose **Send files** or **Send folder** on a device, drop them on the window, or right-click them in
  File Explorer and choose **Send to > Bridgey**.
- **From Linux:** choose **Send files** or **Send folder** on a device, drop them on the window, or use **Send to Bridgey** in
  the file manager (Files, Nemo or Dolphin).
- **From the phone:** tap the attach button in the send bar, or use Android's **Share** menu and choose your computer's name
  or **Send to device**. **Continue in background** closes the sheet while the files go. If the computer is offline, choose
  **Send when it reconnects**: the files wait on the phone for up to 24 hours, with Cancel in Bridgey.
- **From the phone to a server:** open the server's page and tap **Send file**, or pick the server in the list when you attach
  files. It saves them in `~/bridgey-inbox`. The server needs [the `bridgey` command](agent-cli-setup.md) 0.4.0 or newer.
- **Shortcuts on the phone:** long-press Bridgey's icon for Send copied item, Send files and remote control. Select text in any
  app and choose **Send to device** from its menu.
- **Pick several files:** Shift-click the first and last file to select everything between them. Use ⌘-click on a Mac or
  Ctrl-click with an Android keyboard to pick separate files. [All selection shortcuts](file-selection.md).
- **Size:** a single file can be up to 256 GB when both devices run 1.0 or later. In a folder, each file
  can be up to 10 GB, with at most 10,000 files and 2,000 folders. A Mac cannot send a folder to a Windows PC yet.
- **Several files at once:** up to 4 travel together between devices on 1.1, and the rest wait in a queue. On the phone, files
  sent together share one card: "Sending 30 photos to MacBook Pro", "4 of 30 sent". **Cancel** stops them all; **Show files**
  lists them, and each can be cancelled on its own.
- **When the connection drops or Bridgey restarts:** files and folders show "Waiting to continue" and go on from where they
  stopped when the devices reconnect within 24 hours. A file that changed meanwhile is sent whole. **Cancel** also removes the
  unfinished part on the other device. With a device on 1.1 or older, a folder starts its unfinished file again.
- **Where they land:** Android saves to `Download/Bridgey`. Computers save to a `Bridgey` folder in your Downloads. Change it in
  **Settings > Sharing > Files** on a Mac or Linux, or **Settings > Files** on Windows. A file never replaces an existing one.
- **What moved:** the phone and the Mac list it for 7 days, on that device only. Windows and Linux keep the list until Bridgey
  quits.
- **On the phone, a received file's notification** opens the file, with **Share** and **Show in folder**. An APK opens
  Android's installer, which asks before it installs anything. A file that could not be sent or received says so, with
  **Retry** when the phone can send it again.
- **Browsing the phone:** with Files on, your paired Macs, Windows PCs and Linux computers can also look through the phone's photos and the
  folders you added. To stop that, turn off **Let other devices browse this phone** in **Settings > Sharing > Files > More
  options**.
- **Files on Linux:** choose **Files** on the phone's card, or the **Files** page. Double-click opens a folder and Alt+Up goes
  back. Select with Ctrl-click, Shift-click or by dragging over empty space, then choose **Download**, or drag the selection to
  your file manager. To put files on the phone, open a folder there and drop them in, or choose **Add files**. The phone must
  have **Allow other devices to change files here** on. If a phone doesn't show its files, update Bridgey on it.
- **Folders sent to the phone** need Android 10 or later. **Settings > Sharing > Files > Folders sent to this phone** has one
  choice: choose on the sending device, ask on the phone each time, or always save to one of your places. When a folder with
  that name is already there, the phone asks.
- **Hidden files in folders:** a folder skips hidden files (names that start with a dot, such as `.gitignore`) and system
  clutter (`.DS_Store`, `Thumbs.db`). The Mac has two switches to include them, in **Settings > Sharing > Files > More
  options**. Both are off by default.

## Send from your browser

The browser extension sends the page you are on, or a link, from Chrome, Edge, Firefox, Brave or Arc to a paired device. It
needs Bridgey on a Mac or a Windows PC.

1. Turn on **Browser extensions** in Bridgey and add the extension to your browser:
   [steps](install.md#browser-extensions).
2. Click the Bridgey button, choose a device and **Send**, or right-click a link. **Alt+Shift+S** sends the page to the device
   you used last.

## Notifications

Phone notifications can appear on your computer.

1. On the phone, open **Settings > Notifications and calls** and turn on **Notification forwarding**.
2. Allow **notification access** for Bridgey in Android's own screen. If the switch is blocked, see
   [Android blocks a permission](troubleshooting.md#android-blocks-a-permission).
3. On a Mac, allow notifications for Bridgey when asked.
4. Under **Notification apps** on the phone, choose which apps may be shown on your computers. The apps that posted last are at
   the top, and you can search for the others.

With more than one computer, an alert shows on the one you are using and the others keep a quiet copy. When none is in use it
goes to your **Preferred device** (More options), or stays on the phone.

You can dismiss, act on or reply to a notification from the computer when the phone app offers that. Dismissing it in one place
dismisses it in the other. On Linux the buttons depend on your desktop, and Reply may open Bridgey first.

To hide one app on a computer, use the alert's menu on a Mac, **Show notifications from** in Settings on Windows, or **Apps
without banners** on Linux.

On a Mac, click an alert to read it in full in the Alerts window. That window keeps nothing by default; **Keep alerts for 7
days** in **Settings > Phone > Notifications** turns it on. Windows and Linux have a similar history switch, also off by
default. A reply that could not be sent from a Mac comes back as a notification with its text and **Copy**.

### Notification history on the phone

The phone can keep every app's notifications for 7 days, including apps you do not forward. It is off until you turn it on, and
it works with no computer connected.

1. Tap the bell at the top of the home screen, then **Turn on**. Allow **notification access** if Android asks. If
   **Notification forwarding** is on, allowing it also starts sending new notifications to your connected devices. The switch is
   also in **Settings > Privacy**, with **Clear**.
2. Choose **Latest** (by day), **By app** or **A to Z**. In the last two, tap an app to open its notifications. Search works in
   all three.
3. Tap a notification to open it, or its app once it is gone. Swipe to delete, with Undo. The ⋯ menu, or a long press, has Copy
   text, Share, Stop forwarding, Don't keep and Delete.

Apps you chose not to keep are in the page's own ⋯ menu, under **Apps not kept**.

The history never leaves the phone: not to your computers, and not in settings sync, diagnostics or backups. It is encrypted on
the phone. One-time codes are not kept; the row says "Sent a one-time code". Notifications an app marks as secret, and ones that
only show a state (music, downloads, a call in progress), are not kept either.

## Calls

Calls work on a Mac, on Windows and on Linux. The phone places and takes every call, so the sound stays on the phone or its
earbuds.

- **See and answer calls:** on the phone turn on **Settings > Notifications and calls > Calls** and allow Phone access when
  Android asks. The computer then shows incoming and active calls with **Answer**, **Decline** and **Hang up**. Turn on
  the **Calls window** too, in **Settings > Calls** on Windows or **Settings > Phone** on Linux.
- **Calls window:** a keypad, your phone's contacts and recent calls on the computer. Turn it on in the phone's **Calls** card
  and pick the computer under **Devices that can call**. Then turn it on at the computer, in **Settings > Phone > Calls window**
  on a Mac or Linux, or **Settings > Calls** on Windows. On a Mac and Windows, allow the phone there too. The phone asks for
  Phone, Contacts and Call history access.
- **In the Calls window on a Mac,** type digits or a name, then press Return to call. Option-Return starts a WhatsApp call through
  the phone's WhatsApp and Shift-Option-Return a WhatsApp video call. Command-1 and Command-2 pick the SIM.
- **On Linux,** type or paste a number, or type a name, then press Enter. Right-click a row for the contact's other numbers, Copy
  number and WhatsApp. With two SIMs, Bridgey remembers the one you choose under **Call from**.
- **Phone links on Linux:** choose Bridgey when your browser asks what opens a `tel:` link. Calls opens with the number filled in,
  and you press Call.
- **Call a copied number from a Mac:** choose **Call the Copied Number** behind the **+** of the panel's send bar, or press
  Control-Option-P. In apps with macOS Services, select a number and choose **Services > Call with Bridgey RR**. With **Calls** on
  and Phone access allowed on the phone, the call starts at once. Otherwise the phone shows a notification naming the Mac; tap it
  within two minutes to review the number in the dialler.
- **Emergency numbers:** Bridgey never dials them for you. Call from the phone.
- **Contacts and call history on a computer:** two switches that keep a copy on a Mac, a Windows PC or a Linux
  computer, so names show on messages, calls and notifications, and you can search while the phone is away. Each is off by default and works without the
  other. Calling still needs the phone.
  1. On the phone, open **Settings > Notifications and calls > Calls** and turn on **Contacts on computers** or **Call history on
     computers**. Allow the access Android asks for, then pick the computer under **Allowed computers**.
  2. On the computer, turn on **Contacts** or **Call history** in **Settings > Phone** on a Mac or Linux, or **Settings > Calls**
     on Windows, and pick the phone.

  The computer gets names, numbers with their labels, small photos and which contacts are starred, and your last 1,000 calls
  with the number, name, time, length and SIM. It never changes anything on the phone. The copy is deleted when you turn the
  switch off on either device or forget the phone. The Google Play version of Bridgey does not have these switches.
- **Start calls on speaker:** a switch in the phone's **Calls** card, off by default. Phone calls you start from a computer open on
  the phone's loudspeaker, unless a headset is connected. WhatsApp decides its own sound.
- **Quiet media during calls:** a switch in the phone's **Calls** card. What is playing pauses when a call starts and resumes after
  it, on the phone and on the Macs you allow under it. It asks for the access it needs when you turn it on.
  For a call on the Mac itself, such as FaceTime or Zoom, right-click Bridgey's menu bar icon and choose **I'm on a Call**. The
  panel's **Calls** button has it too: right-click it, or press and hold. The panel then shows **On a call**; choose **End**
  when you are done.
- **Phone links on a Mac:** **Settings > Phone > Calls > More options > Phone links > Use Bridgey** sends `tel:` links from your
  browser to Bridgey.

## Codes from messages

When a text message has a one-time code, your computer can show the code and who it is from, with **Copy code**. It is off by
default. The phone's notifications must already reach the computer.

1. **On the computer,** turn it on:
   - **Mac:** **Settings > Phone > Codes from messages > Show codes from text messages**. Then choose who reads them. **On this Mac
     (private)** downloads a small model once (253 MB, macOS 13.3 or later) and reads messages on the Mac. **Cloud (Cloudflare)**
     downloads nothing and sends the message text out; see below.
   - **Windows:** **Settings > Notifications > Codes from messages**.
   - **Linux:** **Settings > Phone > Codes from messages**.

   Windows and Linux find codes with rules on the computer and send nothing anywhere.
2. **On a phone with Android 15 or later,** link the phone to the computer, because Android hides code texts from apps it does not
   trust. Turn on Bluetooth on both. On the phone, open **Settings > Notifications and calls > Codes from messages** and tap **Link
   to** your computer. Android's own dialog finds it, and you tap **Allow** once. This works with a Mac or a Windows PC. Bridgey for
   Linux cannot make the link yet, so there you see codes only if the phone is already linked to a Mac or PC.
3. The phone then says **Code access: allowed**. If it says **hidden by Android** or **not linked**, see
   [no code appears](troubleshooting.md#no-code-appears-for-a-text-message).

**What the cloud option sends.** The Mac sends each message that looks like it has a code, up to 600 characters with its sender, through
Round Robin's relay to Cloudflare Workers AI. Links, phone numbers and other long numbers are taken out first. Neither the text nor the code is stored or logged by the relay. All users share a free
daily allowance. When it runs out, you see the plain notification without **Copy code** until the next day.

### On the phone itself

The phone can find codes too, with no computer connected. In **Settings > Notifications and calls > Codes from messages**:

- **Show codes on this phone** adds a silent notification with **Copy code** when a text message or an email has one. It is off until
  you turn it on. Email covers Gmail, Outlook, Proton Mail and Spark, while **Also read codes in email** is on. The lock screen does
  not show the code, and a copied code is not sent to your other devices by automatic clipboard.
- **Read codes on this phone** is an optional download of 253 MB. Without it, Bridgey uses built-in rules that answer only when the
  wording is clear, in English or Russian. With it, a small AI model on the phone reads the rest. It downloads over Wi-Fi unless you
  allow mobile data, and needs a phone with 4 GB of memory or more. **Delete** removes it.
- **Use Cloudflare for codes** comes on when you turn on **Show codes on this phone**, and has its own switch right under it. Texts
  the phone cannot read itself are sent through Round Robin's relay to Cloudflare Workers AI to find the code.

**What goes to Cloudflare from the phone, and when.** Nothing, until you turn codes on. Then only text messages that look like they have a code, and
only when the phone could not read them and no connected Mac or [server](agent-cli-setup.md) reads codes for it. Links, phone numbers
and other long numbers are taken out first, and the sender is not sent. Emails never go. Neither the relay nor Cloudflare keeps the
text. Each one is listed in the phone's activity. If you had codes on before version 1.2 with the cloud off, it stays off.

All users share a free daily allowance. When it runs out, you see the message's own notification without Bridgey's **Copy code** until
the next day (00:00 UTC). To keep every text on the phone, download the model and turn **Use Cloudflare for codes** off.

A code can be wrong now and then, so check it against the message when it matters.

Android 15 and later hide code messages from Bridgey until you link the phone to a computer (step 2 above). While they are hidden, no
code can be found on the phone either.

On a Mac, a copied code is marked so that clipboard managers skip it, and is cleared after 60 seconds. Codes and message text are
never written to logs or diagnostics.

### Codes from your email accounts

The Mac shows codes from Gmail, Outlook, Proton Mail and Spark when the phone gets a notification for the email. For the emails that
do not notify, such as those in Gmail's Updates tab, a Mac can watch the mailbox itself. Add the account under **Settings > Phone >
Codes from messages > More options > Email accounts > Add**. **Show codes from text messages** and **Also read codes in email** have to
be on, and the code model downloaded.

Most providers ask for an **app password**, a separate password you make for one app:

- **Gmail:** turn on 2-Step Verification for your Google Account, open
  [App passwords](https://myaccount.google.com/apppasswords), type a name such as Bridgey and choose **Create**. Work and school
  accounts may not allow it.
- **iCloud Mail:** sign in at [account.apple.com](https://account.apple.com), open **Sign-In and Security**, then **App-Specific
  Passwords** ([Apple's guide](https://support.apple.com/102654)).
- **Yahoo Mail:** follow [Yahoo's guide](https://help.yahoo.com/kb/SLN15241.html).
- **Fastmail:** follow [Fastmail's guide](https://www.fastmail.help/hc/en-us/articles/360058752854-App-passwords), and give the
  password access to mail (IMAP).
- **Another provider:** choose **Other** and enter its IMAP server. The connection has to use SSL/TLS from the start, usually on port
  993.

Outlook.com and Microsoft 365 no longer accept passwords from mail apps, so they cannot be added yet.

**What an app password can do.** It opens the whole mailbox: anyone who has it can read, send and delete your mail. Bridgey uses it only
to read new mail. It is kept on this Mac, [where other programs you run could reach it](../SECURITY.md#email-accounts-watched-for-codes).
Delete it at your provider when you stop using it; removing the account in Bridgey deletes only the Mac's copy.

**What Bridgey reads.** Only mail that arrives in the inbox while it is watching and, after sleep or a lost connection, mail from the last
ten minutes. It marks nothing as read. Mail is read on the Mac and goes nowhere else. The code shows for ten minutes and is not kept.
The same code by text or from the phone's mail app shows once.

An account's menu has **Try again**, **Change app password**, **Pause** and **Remove**. Its line says what is wrong:

- **Wrong address or app password**, or **Use an app password, not your usual one:** make a new app password and choose **Change app
  password**. Changing your main password can end the old one. Bridgey does not keep trying, because that can lock an account.
- **Blocked by the provider:** IMAP is off for the account, or your organisation does not allow it.
- **Enter the app password again:** the saved password was made on another Mac.
- **The server's certificate is not valid:** Bridgey sent nothing. A public Wi-Fi sign-in page can cause this.

## Text messages

Read and answer your phone's text messages on a Mac, a Windows PC or a Linux computer. It is off until you turn it on.

1. On the phone, open **Settings > Notifications and calls > Text messages**, turn it on and choose your computer in its Devices row.
   Allow SMS access when asked. Contacts access is optional; without it you see numbers instead of names.
2. On a Mac or Linux, turn on **Settings > Phone > Text messages**. On a PC, it is **Settings > Text messages**.

Then, on any of them:

- Open **Messages** to see your conversations, unread ones first. Pick one to read and reply, or use **New message** to write to a
  contact or a number. On a phone with two SIMs, choose the SIM to send from.
- A text's notification has **Reply**. The reply goes through your messaging app when it can, or as an SMS. If replies do not arrive,
  turn on **Send replies as SMS** on the phone.
- Group conversations can be read on the computer; answer them on the phone. Pictures show, but you send them from the phone.
- **Mark as read** also marks the text read on the phone while its notification is still showing there. **Block on phone** opens
  Android's Blocked numbers screen, where you add the number yourself.
- Your messages go only to your own paired computers, encrypted. Bridgey never becomes your default SMS app.

On Linux:

- Enter sends and Shift+Enter starts a new line. Ctrl+Shift+N starts a new message. What you type is kept as that conversation's
  draft until Bridgey quits.
- Right-click a conversation or a message, or press Shift+F10 on it, to mark it read or unread, copy, open a link, or save a
  picture. Click a picture to see it in full.
- **Forget messages** in **Settings > Phone** deletes the conversations kept on the computer. On Linux nothing is kept after
  you quit unless you turn on **Keep conversations on this computer**. The files there are not encrypted.

On a Mac you can also:

- pin, mute, archive or delete a conversation: right-click it, swipe it, or use the buttons above it. **Select** (or Command-click)
  acts on several at once.
- search every message kept on the Mac with Command-F, mark read or unread with Shift-Command-U, and delete with Command-Delete.
- right-click a message to copy, forward or delete it, or see its details.

These choices stay on the Mac. Deleting a conversation removes it from the Mac only, and it comes back when a new message arrives in it.
An archived one comes back too, unless it is muted. Turning Text messages off, or forgetting the phone, deletes the copy on the Mac.

When the connection drops while a text is going out, the computer says the phone didn't confirm it. It may have been sent, so Bridgey asks
before it sends the text again.

## Remote control

### The phone as a touchpad, keyboard and slides remote

This works with a Mac. It is off on both sides until you turn it on.

1. **Mac:** open **Settings > Control > Remote control**, turn it on, and choose the phone in its Devices row. macOS asks for
   Accessibility access.
2. **Phone:** turn on **Settings > Control > Remote control**. The Mac's page on the phone then shows **Remote control**.
3. Start a session. While it runs, the Mac shows a pill at the top of the screen with **Stop**. Control-Option-Escape on the Mac also
   stops it.

The Mac keeps a record of sessions for 30 days (device, times and counts, never what you typed). You can clear it in the same place.

### See and control the phone's screen

This works from a Mac, a Windows PC or a Linux computer.

1. On the phone, turn on **Settings > Control > Share screen with other devices**.
2. On the computer, turn on **Show phone screens** (**Settings > Control** on a Mac, **Settings > Remote control** on Windows,
   **Settings > Phone** on Linux).
3. Click the phone and choose **Show Screen**, or **Screen** on Linux. Android may ask on the phone before it shares.
4. To also tap and type on the phone from the computer, turn on **Bridgey control** in Android's accessibility settings. Bridgey has a
   button that opens them. Then choose **Control** in the window.

The phone always shows that it is being viewed, with **Stop**. If nobody is there to approve Android's question, a phone with
Android 11 or later and Bridgey control on sends screenshots instead, about 3 a second. Tap **Use video** on the phone for a smooth
picture.

On Linux the picture needs an H.264 decoder for GStreamer. The packages recommend one, and if none is installed the window says so and,
on Debian, Ubuntu and Fedora, shows the command that adds it. F9 starts and stops control, and F11 is full screen.

### See and control a Mac from the phone

1. On the phone, turn on **Settings > Control > See Mac screens**.
2. On the Mac, open **Settings > Control** and find **This Mac's screen**. Allow Screen Recording when macOS asks.
3. On the phone, open the Mac's page and tap **See screen**. **Control** works only if the Mac also allows this phone under **Remote
   control**.

### Unattended access

**Unattended access** is on by default on the phone and the Mac. While it is on, your own paired devices can see a screen you share without
asking each time. On the phone they can also control it once Bridgey control is on. It never applies to servers. Turn it off in
**Settings > Control** on either device, or choose for each device: **Off** or **Not shared**, **Ask each time**, or **Allow without
asking**. The phone also has **View only**.

## Media on all your devices

With **Media controls** on, your devices can control each other's music and videos. Turn it on in **Settings > Sharing** on the phone and
the Mac, **Settings > Media and actions** on Windows, or **Settings > Control** on Linux.

- **On the phone:** a computer's page has the controls for what plays there. This works with Macs, Windows and Linux.
- **On the Mac:** the menu bar panel shows what plays on your phones, your other computers and this Mac. With more than one, pick the
  device at the top. A control the app does not offer is not shown.
- **The phone needs notification access** to see what its apps play. Bridgey does not read your notifications for this.
- **What the phone shows:** title, artist, artwork and the app's name, to your own Macs only. An app that is off in **Notification apps**
  is left out. To share nothing, turn off Media controls on the phone.
- **Which player on the Mac:** **Settings > Sharing > Media > Player**. Automatic follows whatever plays.

Titles and artwork go only between your own paired devices, never to servers, and are not kept.

## Connect away from home

Your paired devices stay connected when they are not on the same Wi-Fi, with no VPN on the phone. It is on by default.

- **What it contacts.** While it is on, Bridgey keeps a connection to `connect.roundrobin.in`, which helps your devices find each other.
  They connect directly when they can. When they cannot, the traffic goes through a relay, run by Cloudflare or by Round Robin.
- **What those servers see.** A random key for each device, your devices' public IP addresses, and the timing and size of the encrypted
  traffic. They never see device names, file names or anything you send. More in the
  [privacy policy](https://roundrobin.in/bridgey/privacy).
- **Turn it off.** **Settings > Devices > Connect away from home** on the phone, the Mac or Linux, and **Settings > Away from home** on
  Windows. With settings sync on, turning it off on the phone or a Mac turns it off on the others too. It stays off, including after
  updates. The same Wi-Fi keeps working either way.

If you already use Tailscale, Bridgey can use that private network too, and it does not depend on the switch above. See
[Connect Bridgey through Tailscale](tailscale-setup.md).

## Pair a device that is somewhere else

An invite pairs two of your own devices that are not on the same network. Both need Bridgey 1.2 or later, with Connect away
from home on.

1. On one device choose **Make an invite**: under **Pair a device** on the phone, Windows and Linux, and in
   **Settings > Devices > Pair a new device** on the Mac. On a server, run `bridgey pair --any`.
2. On the other device open the link, paste it in the same place, or scan the QR code with the phone. On a server, run
   `bridgey pair --join "LINK"`.
3. Check that both screens show the same six digits, then confirm on both.

The invite works once and ends after 10 minutes. **Cancel** ends it at once. Send the link only to yourself: anyone who has it
can try to pair, and the code is how you tell.

Everything is off for a device paired this way. Choose **Turn on the usual features** to treat it like your other devices, or
turn on what you want one by one. Its page always says **Paired by link**.

## Account

Optional. Bridgey does everything without one, and setup never asks for it. With one, a new or reset phone gets your devices, your
settings and your notification app choices back after one yes, and you can remove a lost device from all the others at once.

On the phone it is **Settings > Devices > Account**. There are two ways, and you can use both:

- **Continue with Tailscale**, if you use [Tailscale](https://tailscale.com) already. Nothing about you reaches a Round Robin server.
- **An account** with Google, or with an email address and a password. This also works away from Tailscale, and has a recovery key.
  A build without account servers shows only Tailscale.

**What we store.** For an account: your email, sign-in times and IP addresses, and one locked copy of your list of devices, your
settings and each device's own switches. The key to the copy is only on your devices and in your recovery key, so we cannot open it. It never
holds messages, files, the clipboard, codes or passwords. With Tailscale alone we store nothing: your devices pass the list on to each other.

### Turn it on

1. Choose Google, Tailscale, or an email address and password. A new address gets a six-digit code to type in.
2. With an account, Bridgey shows your **recovery key** once. Copy it or save it as a PDF, then type its last four characters. We cannot
   recover it for you. While the key shows, Android blocks screenshots and screen sharing, and Bridgey does not send the copied key to your
   other devices.
3. Devices you had already paired are listed under **Paired with this phone only**. Tap **Add** next to one, then say yes on it. It needs no
   code. Servers and guests cannot be added.

With Tailscale, Bridgey asks whether you set this up on another device. If you did, choose **Yes** so that this phone joins it.

### Get your devices back on a new phone

1. On the welcome screen tap **Get your devices back**, or later open **Settings > Devices > Account**. Sign in, or continue with Tailscale.
2. Open Bridgey on a device you have. It asks **Add a phone to your devices?** Bridgey looks for this when it opens, when it is back on a
   network and every five minutes while it runs. A device on the same network can also be asked from the new phone, with **Ask**.
3. Check that both screens show the same six digits, then confirm on both. The device you have asks for its screen lock.

With no device left, tap **Use my recovery key**. Bridgey shows the devices it found before it changes anything. **Remove every other device**
starts the list again with this phone alone, for when a stolen device may have changed it. You then get a new recovery key.

With Tailscale, one of your computers also checks with its own Tailscale that the new phone is yours. If you said yes on a phone, the new one waits
until a computer has done that. Android's own permissions always need a tap again.

### Say yes to a new device

Compare the code, then choose:

- **All my devices:** every device on your list trusts it.
- **Only this phone:** nobody else hears of it, and it does not get your settings.

**Not me** refuses it, and with an account nobody can ask again for a day. A device added this way starts with the usual features. Seeing this phone's
screen, controlling it, remote control, Mac actions and Mac screens stay off for it until you turn them on here.

### Lost or stolen device

Tap **Remove** next to it and confirm with your screen lock. Every other device forgets it when it next connects; one that is off trusts it until
then. What the device already has stays on it. Removing **this phone** takes it off the list; devices you paired with a code on it stay paired.

If somebody makes a **new recovery key**, every device says which one made it and when the old key stops, seven days later. If it was not you,
tap **Remove** on that notice.

### Sign out, save a copy or delete

- **Save a copy** writes a readable file with your devices, your settings and what our servers hold. It has no keys in it.
- **Sign out** keeps this phone on the list and its devices paired. It gets changes from your other devices.
- **Delete account** removes the account and its copy at once, and from our backups within 14 days. Devices stay paired. If you signed in with Google,
  it opens the browser to confirm.

### On the Mac

Open **Settings > Devices > Account**.

- **Continue with Tailscale** needs [Tailscale](tailscale-setup.md) on this Mac, connected. Nothing is stored with us, and there is no recovery key.
- **Google, or an email address and a password.** Google opens in your browser. A new address gets a six-digit code to type in. A build without
  account servers shows only Tailscale.
- With an account, Bridgey shows your **recovery key** once. Copy it or save it as a PDF, then type its last four characters. We cannot recover it
  for you. The window never appears in a screen recording or on a phone that shows this Mac's screen, and the copied key is not sent to your other
  devices.
- Devices you had already paired can join too. Say yes on each one; it needs no code.

**Restore a Mac.** Choose **Restore from my other devices** on setup's first screen, or **I already have an account** in Settings. Sign in, then open
Bridgey on a device you have. Compare the six digits and say yes on both. With no device left, choose **Use My Recovery Key**. Bridgey shows the devices
it found before it changes anything. Your settings come back; macOS asks for its own permissions again.

**When a new device asks,** a window opens on this Mac. Bridgey looks when it opens, when the network comes back and every 5 minutes. On Tailscale it
looks for a new device for 10 minutes after you open Bridgey or its panel. Compare the code, then choose **All my devices** or **Only this Mac**. **Not Me**
refuses it, and stops new requests through your account for a day.

A device added this way starts with the usual features. Remote control, Mac actions and this Mac's screen stay off for it until you turn them on in
**Settings > Control**.

**Lost or stolen device.** Click **Remove** next to it. Your other devices forget it when they are next online, and trust it until then. It keeps what it
already received.

**A new recovery key you did not make** shows at the top of Account, with the device that made it and the day the old key stops. Click **Remove** there if you do
not know why.

Adding, removing, restoring and making a recovery key ask for Touch ID or your Mac's password, and do not work while a phone controls this Mac.

**More options** has:

- **New Recovery Key:** the old one works for 7 more days, or stops at once if you type it.
- **Save a Copy:** a readable file with your devices, your settings and what our servers hold. No keys.
- **What We Store.**
- **Delete Account:** the account and its box go at once, and from our backups within 14 days. If you signed in with Google, it opens the browser to
  confirm.

**Sign Out** keeps this Mac on the list. To take it off, click **Remove** next to **This Mac**. Devices you paired with a code stay paired.

### On iPhone and iPad

Open **Settings > Account**.

- **With an account:** continue with Google, or with an email and a password. Bridgey then shows your **recovery key** once. Save it:
  nobody can recover it for you, and it brings your devices back when you have none of them left.
- **With Tailscale:** nothing is stored with us. Connect Tailscale first. There is no recovery key, so keep more than one device on the list.
- **Add devices you have paired already** under **Paired, not on your list**, then answer on the other device.
- **A new iPhone or iPad:** choose **Restore my devices** on the first screen, then open Bridgey on a device you have, on the same Wi-Fi or
  over Tailscale. Compare the code on both and answer on the other device. With an account you can use the recovery key instead.
- **When a new device asks,** Bridgey shows it while it is open. Compare the code and choose **All my devices** or **Only this
  iPhone**. **Not me** refuses it, and for a request through your account also stops new ones for a day.
- **Remove** takes a device off for all of them. One that is switched off trusts it until it next connects, and the removed device keeps
  what it has received.
- **New recovery key:** the old one works for 7 more days, or stops at once if you type it. When another of your devices makes one,
  every device shows it. If that was not you, remove that device.
- **Sign out** keeps the list and your pairings. **Delete account** removes the account and its saved copy, and your devices stay paired.

Adding, removing, restoring and a new recovery key ask for Face ID, Touch ID or your passcode. Seeing a device's screen, and showing it
yours, stay off for a device that came through the list until you turn them on for it.

### On Windows and Linux

Open **Settings > Account** on Windows, or **Settings > Devices > Account or Tailscale** on Linux.

**The first device.** Choose Google, Tailscale, or an email address and password. With an account Bridgey shows your recovery key once: copy it or
save it as a PDF, then type its last four characters. Bridgey then offers the devices this computer is paired with. Each one asks there first.

**A new device, or one you set up again.** Choose **Restore this PC** (Windows) or **Restore this computer** (Linux) on the first screen, or the
same way in Settings.

1. Open Bridgey on a device that is on the list. It looks for a request when it opens, when it reconnects and every five minutes. On the same
   network, or with Tailscale, you can also choose the device from the list on the new one. A computer on the list shows a phone that uses the
   same Tailscale account under **Settings > Account**: choose **Add** there.
2. Check that both screens show the same six digits.
3. On the device you have, choose **All my devices**, or **Only this PC** (**Only this computer** on Linux) to trust it there alone. Then enter your
   PIN or password. **Trust on all my devices** is there later without a new code.

No device to hand? With an account, choose **Use my recovery key**. It shows the devices before it changes anything.

A new device starts with the usual features. Seeing and controlling screens stays off until you turn it on for that device. After a yes on a phone,
the Tailscale way needs a computer on the list to see the new device too, when there is one.

**On the list:**

- **Remove** takes a device off for all your devices. One that is offline trusts it until it next connects. **Forget** is for this computer only.
- **New recovery key** makes another. Type the old one to end it at once; without it, the old key works for 7 more days. Every device then says
  who made the new key and when the old one stops, so you can remove a device that should not have done it.
- **Save a copy** writes a readable file with the list, your settings and what we hold about you. It has no keys.
- **What we store** says it in a few lines.
- **Sign out** ends the sign-in on this computer, which stays on the list. **Leave** takes this computer off it.
- **Delete account** removes the account and the locked copy. Your devices stay paired.

Windows asks for your PIN, face, fingerprint or password before the list changes, and Linux for your password. A Windows user without either has to
set one up first. On Linux this needs polkit and Bridgey from its package.

**Tailscale** must be installed and connected, with the same account on both devices. Shared devices, servers with tags and other people on a work
network are refused. On Windows, Tailscale has to run for the Windows user who uses Bridgey. On Linux, Bridgey shows the command when Tailscale is
stopped or signed out.

## Update channels and updates

Bridgey updates itself. Open **Settings > App > Updates** on the phone, the Mac or Linux, or **Settings > Updates** on Windows.

| Channel | For |
| --- | --- |
| **Stable** (default) | Tested releases. Best for most people. |
| **Beta** | New features before they reach Stable. |
| **Nightly** | Built from every change. Expect rough edges. |

Switching to a steadier channel never installs an older version; it waits for that channel's next newer build. The phone and the Mac check
daily. Windows and Linux check when Bridgey opens, at most every six hours. **Check now** checks at once.

An update installs when you choose **Install**. Linux then asks for your password. On Android 12 and later an update usually finishes
without a second tap; when Android still wants one, Bridgey shows "Tap to finish updating Bridgey".

The phone installs an update only if it is signed with the same certificate as the installed app. The computers install one only if it
carries our release key's signature. What that does and does not protect against is in [the security policy](../SECURITY.md).

### Update all

When one of your devices has an update, **Update all** appears on the phone's home screen and in the Mac's panel, and in **Settings > App >
Updates** on both. It updates the phones and Macs connected to the device you are using, then that device. Windows, Linux and servers are not
included; update those on the computer itself.

1. Tap **Update all**. The preview lists each device with its version now and after, and its channel. Devices it skips are listed with the
   reason.
2. Confirm. The other devices update and restart on their own. The device you are using goes last, after a 10-second countdown; choose
   **Later** to restart it when you are ready.
3. Watch each device's progress. A device that fails shows **Retry**. "Waiting for you on Pixel 8" means the phone wants a tap: open the
   notification there.

A device that stops getting anywhere is given up on after 3 to 10 minutes and says "it took too long", or "nobody confirmed it there" when it
waited for a tap. The others carry on. If it finishes later, its row changes to updated.

**Devices one step away.** A Mac or phone can pass Update all on to the devices paired with it. Turn on **Can also update my other
devices** there for the device you start from: on a Mac in **Settings > App > Updates > More options**, on the phone as **Update my
other devices too** on that device's page. It is off until you do. Each device's result shows on the one that passed the request on. It is not
offered for servers or for devices paired by link.

Each device stays on its own channel. If a device starts again on its old version, Bridgey says "Update didn't apply" and does not try that
version again by itself. To stop other devices from starting updates on one device, turn off **Let paired devices start updates on this phone**
(or **Mac**) in its **Settings > App > Updates > More options**.

### Update all devices automatically

With **Update all devices automatically** on, a new version reaches every connected phone and Mac without a tap. It is in **Settings > App >
Updates**, off by default on Stable and on by default on Beta and Nightly. Your devices check every 6 hours on Stable, and every 30 minutes on
Beta and Nightly.

- It waits while you are on a call, sharing your screen, using remote control, moving files, or in setup or pairing.
- A short notice says what is updating. Bridgey restarts after 60 seconds; choose **Later** to put it off for an hour. After three Laters it
  waits until you step away.
- With settings sync on, turning it on or off on one device does the same on the others.

On a Mac you can also start it from Terminal: `"/Applications/Bridgey by Round Robin.app/Contents/MacOS/BridgeyMac" --update-all` checks now,
updates the connected phones and then the Mac, and prints what it did.

## The same settings on every device

Change a setting on one of your devices and the others follow. It is on by default. The first time two devices sync, one of them
asks whether to use the other's settings or keep its own.

- **Not everywhere the same?** A small mark appears beside the setting. Click or tap it to see what each device has, and choose
  **Apply to all** to use this device's value everywhere.
- **Keep a setting on one device.** Choose **Only on this phone** (or Mac, PC, computer) behind the mark. To get there before anything
  differs, press and hold the setting on the phone, or right-click it on a computer.
- **A device that was off** takes the newer value when it is back. If you changed the same setting on both, the later change wins.
- **With an [account or Continue with Tailscale](#account)** a change reaches every device on your list, also two that were never paired. A
  device you just set up takes your settings without asking.
- **You choose these on each device:** remote control, Mac actions and screen sharing. Permissions, pairing and folders stay on each device too.
- Two computers that are not paired with each other still follow each other through a phone or Mac paired with both. A guest, a server or a
  device paired by an invite takes no part in that.
- **Turn it off** for every device with **Sync settings with paired devices** in Settings > App (General on Windows and Linux), or for one
  device on its own page.

## Permissions

Bridgey asks for each optional permission only when a feature needs it. If you decline, only that feature stays off.

On the phone and the Mac, **Settings > Privacy > Permissions** lists every permission with its state and a **Manage** button that opens the right
system screen.

On the phone:

| Permission | Used for |
| --- | --- |
| Notifications (Android 13+) | The connection notification, transfer progress and Send copied item |
| Notification access | Forwarding phone notifications, codes, what the phone plays, and the notification history on the phone |
| SMS | Text messages: your conversations on the computer and sending replies |
| Contacts | Text messages and the Calls window: names instead of numbers, and finding a contact. Contacts on computers |
| Phone | Call status and Answer, Decline, Hang up; choosing the SIM |
| Call history | Recent calls in the Calls window. Call history on computers |
| Camera | Taking a photo when a Mac asks for one, after you tap, and scanning a server's pairing code |
| Do Not Disturb access | Following a Mac's Focus |
| Bridgey control (Accessibility) | Letting a device you allow tap and type on the phone while it sees the screen |
| Photos and videos | Choosing files to send, letting your computers browse them, and sending the last screenshot or recording (needs all of them) |
| Battery optimisation | Staying connected while the phone sleeps |
| Install unknown apps | Installing Bridgey's own updates |
| Bluetooth companion link | Codes on Android 15 and later |
| Logs (one-time ADB step) | The optional "Background clipboard (advanced)" in the developer menu |

On the Mac: Local Network (always), Notifications (phone alerts), Bluetooth (linking for codes), Accessibility (remote control, Lock from the phone,
pasting from Clipboard History), Screen Recording (showing this Mac's screen on a device you allow), system audio (muting a player during calls) and
Automation (Music or Spotify, and the browser tab you send). Bridgey does not ask for the microphone. Android may want Location turned on while you
link a phone for codes.

## Reset local data

On the phone, open **Settings > Privacy > Reset Bridgey on this device**. There are two choices, and each lists what it will delete before you confirm:

- **Reset settings:** your preferences, back to defaults. The notification history is deleted. Pairings and activity stay.
- **Erase everything:** settings, activity, histories, logs, caches, the code model, paired devices and this phone's account keys. You must pair again, or get your devices back with your
  [account](#account).

On the Mac, **Settings > Privacy > Reset Bridgey on this Mac** has smaller choices too, such as only activity and logs, or only downloaded models and
caches.

Windows and Linux have no reset yet. To start again there, quit Bridgey and delete its data folder, which is listed under
[uninstall](install.md#uninstall).

Resetting one device does not change the others.

## Developer menu on the phone

Tap **Settings > App > About > Version** five times to show **Developer and experimental** at the end of the App page. It holds the transfer and
performance tests, **Background clipboard (advanced)**, **Keep Wi-Fi awake** (Android 13 and older), **Reset away-from-home identity** and, under More
options, what the diagnostics log records. **Hide** puts the menu away and changes nothing in it.

## Uninstall

**Forget** the device on your other devices first, then follow [the steps for your system](install.md#uninstall). Files you received stay.

## Troubleshooting

Problems and fixes are in [Troubleshooting](troubleshooting.md): devices that do not find each other, notifications that stop, the clipboard on Android,
Mac permissions, away-from-home connections and updates.
