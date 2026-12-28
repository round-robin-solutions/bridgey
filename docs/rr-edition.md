# Bridgey by Round Robin

Bridgey by Round Robin is Round Robin's edition of [Bridgey](https://github.com/singeol/bridgey),
the open-source Android and macOS bridge by Semyon Mikhailov (MIT licence). It is a separate
app with its own identity, signing keys and self-updates, published from
`round-robin-solutions/bridgey`. It extends the upstream wire protocol; new pairing requires
protocol 2 on both peers. See [pairing compatibility](compatibility.md#pairing-with-other-bridgey-versions).

## What differs from upstream

The [edition roadmap](../README.md#roadmap) records implemented features and remaining work.
Settings search shipped in Beta 23 (2026-11-04); its live keyboard, scroll and jump checks on both apps were
done on 2026-11-26 ([Settings search](#settings-search)).
v0.10 is still stabilisation, before the v1.0 protocol freeze and wider device acceptance.

| Area | Upstream | This edition |
| --- | --- | --- |
| Android application id | `dev.bridgey.android` | `in.roundrobin.bridgey` |
| macOS bundle id | `dev.bridgey.mac` | `in.roundrobin.bridgey` |
| Name | Bridgey | Bridgey by Round Robin (launcher label "Bridgey RR"; macOS `CFBundleName` "Bridgey RR") |
| macOS app file | `Bridgey.app` | `Bridgey by Round Robin.app`, so both can sit in /Applications |
| macOS pairing state | Keychain items `dev.bridgey.mac.trust`, `dev.bridgey.identity` | private file `~/Library/Application Support/in.roundrobin.bridgey/trust-v3.json` (0600, no Keychain prompts after updates; older Keychain items are moved once, see [rr-mac-signing.md](rr-mac-signing.md)) |
| macOS support folders | `~/Library/Application Support/Bridgey`, `~/Library/Caches/Bridgey` | `.../in.roundrobin.bridgey` |
| macOS legacy import | reads the old `BridgeyMac` defaults suite | never reads it (it belongs to upstream) |
| URL handler name, Services item | `dev.bridgey.mac.phone`, "Call with Bridgey" | `in.roundrobin.bridgey.phone`, "Call with Bridgey RR" |
| Android clipboard task affinity | `dev.bridgey.android.clipboard_action` | `${applicationId}.clipboard_action` |
| Updates | none (manual downloads) | Stable, Beta and Nightly channels, in-app updates, **Update all** for every connected device, and **Update all devices automatically** (draft `updates_draft1`, see [Update all](#update-all)) |
| Releases | GitHub Actions on `v*` tags | `scripts/rr/release.sh` on our own machines; `release.yml` is manual-only |
| Android design | Material defaults | Direction B "Stream": device rings, activity stream, send bar (Round Robin theme) |
| Android activity stream | none | Local, private history of what moved between devices (see below) |
| macOS design | SwiftUI defaults | Direction B "Stream": 360 pt menu-bar panel with device chips, live cards, activity stream, media card, dock and send bar; Settings window with a sidebar (Round Robin theme, bundled Space Grotesk and Inter) |
| macOS activity stream | none | The same private, local history on the Mac (see below) |
| Remote control | planned for 0.7 | Phone as touchpad, keyboard and presentation remote for the Mac, through the draft `remote_input_draft1` (see below) |
| Phone screen on the Mac | planned for 0.9 | View-only prototype: the Mac shows the phone's screen in a window, H.264 from MediaProjection to VideoToolbox over the session, off by default on both sides (draft `screen_draft1`, see below and [screen-sharing.md](screen-sharing.md)) |
| Mac controls the phone | none | Unattended access, on by default on the phone: your Macs control it without asking, never agents or servers; each Mac can be Default, Off, Ask each time or Allow without asking, and Android's accessibility service (Bridgey control) must be on. Taps, drags, scrolling, Back, Home, Recents and, on Android 13 and later, typing, from the phone screen window (draft `phone_control_draft1`, see below) |
| Mac screen on the phone | none | Unattended access, on by default on the Mac: your phones see it without asking, never servers; each phone can be Default, Off, Ask each time or Allow without asking. The phone shows the chosen Mac display and, when that phone also has remote control, taps and types on it; H.264 from ScreenCaptureKit and VideoToolbox over the session (draft `screen_control_draft1`, see below and [screen-sharing.md](screen-sharing.md)) |
| Files 2.0 | planned for 0.8 | Folders both ways; Mac "Phone files" window (photos and videos, recent documents, granted folders) with instant thumbnails, Quick Look, drag out and in; Android attach sheet; Mac send sheet, Tray, menu-bar drops and send optimisation; Finder metadata and transfer history (drafts `folders_draft1`, `places_draft1`, `files_browse_draft1`, `folders_receive_draft1`; see [files-browse.md](files-browse.md)) |
| Connect away from home | none (LAN only) | On by default, one switch to turn it off (Settings > Devices > Connect away from home): paired devices reach each other off the home network, directly or through a Round Robin relay that sees only ciphertext. It keeps a connection to `connect.roundrobin.in` and uses a relay only when the same Wi-Fi is not available (draft `connect_draft1`, see [Connect anywhere](connect-anywhere.md)) |
| Settings sync | none | On by default, one switch to turn it off (and one per device): feature switches and shared preferences stay the same on paired devices; a phone with two Macs carries changes between them. Permissions, per-device grants, pairing and folders never sync; a device that differs shows "Different on <device>" with Apply to all, and every change from another device is in the activity stream (draft `settings_sync_draft1`, see [folders-and-settings-sync.md](folders-and-settings-sync.md) 8.4) |
| Codes from text messages | none | Opt-in: the Mac shows "Code 482913 from HDFC Bank" with Copy code, read on the Mac by a small downloaded model (default) or, if chosen, through Round Robin's relay to Cloudflare Workers AI; a companion link lets Android 15+ show Bridgey the codes (draft `sms_codes_draft1`, see below). Also from email: Gmail, Outlook, Proton Mail and Spark notifications, read on the Mac only (draft `email_codes_draft1`, [codes-from-email.md](codes-from-email.md)) |
| Text messages | notification replies only | Opt-in, off by default: SMS conversations on the Mac (Messages window with conversations, new messages to a contact or number, delivery status, the SIM per conversation, MMS images read only) and a Reply field on every text message notification; incremental sync over the encrypted session, no cloud (draft `sms_draft1`, see below and [sms-call-policy.md](sms-call-policy.md)) |
| Calls window | `calls.v1` (one number from the Mac) | Opt-in, off by default, per device on both sides: a Mac Calls window with a keypad, contact search on the phone, recent calls and the SIM; calls go through the phone, WhatsApp voice and video through the phone's WhatsApp, and "Open in WhatsApp on this Mac" when WhatsApp Desktop is installed. Call audio stays on the phone (draft `dialer_draft1`, see below and [sms-call-policy.md](sms-call-policy.md)) |
| Agent commands | none | Released `bridgey` CLI for Linux and macOS: pairing, files, clipboard, notifications, questions, device status and codes, gated by per-server permissions and audited on the phone ([setup](agent-cli-setup.md)) |
| Codes without a Mac | none | Shared Rust reader on a server with Detect codes enabled, or separately enabled SMS-only cloud detection on the phone; the default CLI package omits local detection ([mesh-and-codes.md](mesh-and-codes.md#phase-2-2026-11-04)) |
| Pairing over the tailnet | none | Mac–Mac, server–Mac and server–server by Tailscale address; new peers start restricted until explicitly trusted. Full mesh invites remain deferred ([mesh-and-codes.md](mesh-and-codes.md#pairing-over-the-tailnet)) |
| Settings search | none | Mac and Android since Beta 23: names, descriptions, synonyms, typo tolerance, grouped results, and jump/highlight. Live checks done 2026-11-26 ([Settings search](#settings-search)) |

Unchanged on purpose: the Bonjour service type `_bridgey._tcp`, the default
port 42458, and the Kotlin and Swift package names. Because the port is the
same, the upstream app and this edition cannot both accept connections on one Mac at the same
time; quit one of them.

UserDefaults, Android SharedPreferences, Android Keystore keys, notification channels and the
FileProvider authority (`${applicationId}.fileprovider`) are already per app, so they needed no
change.

Edition settings live in one file, `rr-edition.properties`: app id, names, the next version,
the GitHub repository, the feed base URL and the expected Android certificate fingerprint.
Gradle, `macos/build-app.sh` and `scripts/rr/*` all read it. The Sparkle public key is in
`macos/Resources/Info.plist` (`SUPublicEDKey`).

### Android activity stream and privacy

The Android home screen shows what moved between your devices, newest first. It is kept only on
the phone: at most 200 items for seven days, in an owner-only file (`0600`) in no-backup storage,
and cleared from Settings > Privacy > Activity. It never goes into diagnostics or logs.

What an item stores: the kind of event, the device, the time, a count, and depending on the kind:

- files: the name of the file you sent or received, and for a received file or folder the content
  address it was saved at, so a tap can open it;
- forwarded notifications: the app's name and package, grouped per app within 15 minutes
  ("4 WhatsApp alerts"), the devices that received them and which of them alerted, and Bridgey's
  own hashed notification IDs. Never notification titles or text, or Android's notification key (the
  optional notification history below is a store of its own);
- incoming calls: the caller as shown in the call notification, when there is one, whether it was a
  phone call or an app's call, and the app's package for an app's call;
- links: the address, for the same seven days.

Clips are not in this list since 27 December 2026. The clipboard history is a store of its own: the text and
images Bridgey moved, for 7 days, at most 500 unpinned items, 10 MB each and 200 MB in all, in owner-only files in
no-backup storage, not encrypted by Bridgey. Clips marked sensitive, clips that are only a one-time code, and files
are never kept. Settings > Privacy > "Keep clipboard history" stops it, and Clear deletes it.

Phone numbers are never stored in a field of their own. Settings > Privacy > "Show previews in
activity" (on by default) turns previews, app names and packages, callers and link addresses off:
new items then store none, and existing ones are hidden. Removing a row removes only the row, never
the file, link or notification it is about.

### Android notification history and privacy

Off until turned on (the bell on Home, or Settings > Privacy). It then keeps every app's
notifications, forwarded or not, for 7 days: the app, title, text and time. It stays on the phone. No
session, settings sync, diagnostics report, log, agent command or the file browser can read it;
`NotificationHistoryPrivacyTest` pins the few files that may.

- **Not kept:** group summaries, ongoing, media, progress and foreground-service notifications,
  ringing calls, notifications an app marks secret, apps the person left out, and everything while
  Bridgey is turned off.
- **One-time codes:** a notification that holds a code, or whose text Android hid, keeps its app and
  time and says "Sent a one-time code". The phone finds codes by pattern, not with the Mac's model,
  and hides when in doubt, so an offer code can be hidden too.
- **Once each:** a repost with the same text adds nothing, each message of a conversation is kept
  once, and the person's own replies are not kept.
- **Limits:** 7 days, 5,000 notifications (about a week at 700 a day) and 8 MB, oldest out first; at
  most 4,000 characters of one text.
- **At rest:** `noBackupFilesDir/notification-history/`. Each row is sealed with AES-256-GCM under a
  random key, which an Android Keystore key wraps. Only a row's number and time are in the clear.
  Damaged data or a lost key starts an empty history.
- **Deleting:** Clear, Reset settings and Erase everything delete the rows and the key.

### macOS activity stream and privacy

The Mac panel shows the same kind of stream with its own rules: at most 200 items for seven days,
one-line clipboard previews of at most 80 characters, alert app names grouped per device and app
within 15 minutes, callers from forwarded call notifications, file names, and nothing else. It is
kept in `~/Library/Application Support/in.roundrobin.bridgey/activity-stream.json`, owner-only
(`0600`), and cleared from Settings > Privacy. Clipboard content that a password
manager marks as concealed (`org.nspasteboard.ConcealedType`, 1Password's marker) is stored as
"Hidden". Settings > Privacy > "Show previews in activity" (on by default) works as on Android.
Nothing from the stream is logged or exported with diagnostics.

### macOS Automatic clipboard

Settings > Sharing > Clipboard > "Automatic clipboard" (on by default, like Universal Clipboard; it can be
turned off for one device under More options) sends what you copy on the Mac to the connected phone.
It uses the existing `clipboard.update` / `clipboard.rich` messages and acknowledgements, so the
wire protocol is unchanged and upstream peers receive it like a manual send.

- It runs only while connected with Clipboard on for both devices: the Mac polls
  `NSPasteboard.changeCount` every 0.5 s, and the timer stops otherwise.
- A change is sent once the pasteboard has been still for 300 ms (a burst sends only the last copy).
  What is already on the clipboard when the connection starts is not sent.
- Never sent: content marked `org.nspasteboard.ConcealedType`, `TransientType`,
  `AutoGeneratedType` or `com.agilebits.onepassword`; empty or non-text content; text over 32 KiB
  (one quiet status, no retry).
- No loops: a clip received from the phone records its `changeCount` and a hash of its text, and
  the same text is never sent twice in a row.
- The activity stream marks these sends "Automatic". Received clips look the same either way on
  the wire, so they are recorded like manual ones.

### Images, files and long text (draft protocol)

On the Mac, Settings > Sharing > Clipboard > "Copy images and files" (on by default) lifts the 32 KiB limit between two
edition devices: images, videos, several files at once, and text of any size. It works like
Universal Clipboard: the other device learns about a copy at once, and the data moves when you
paste, with progress for big items. "Send right away up to" (5, 25 (default) or 100 MB, or Always
ask when pasting) pushes small copies straight away so pasting them is instant. On the phone neither is a
setting any more (27 December 2026): images and files go with Clipboard and the limit is 25 MB, except where
the person had chosen less, which holds until they turn Clipboard on again. The messages are
the draft `clipboard_files_draft1` in `docs/protocol.md`; with an upstream peer, or with the switch
off on either side, only text up to 32 KiB moves, as before.

- Mac: pasted items are lazy pasteboard items; files paste as files from
  `~/Library/Application Support/in.roundrobin.bridgey/ClipboardCache`. Items not yet on the Mac
  carry `org.nspasteboard.TransientType`, so clipboard managers do not pull a 2 GB video on copy.
- Android: pasted items are `content://in.roundrobin.bridgey.clipboard/...` URIs from a
  non-exported provider; lazy items stream through a pipe, with a progress notification and Cancel
  from 1 MB. Text up to 256 KiB is set as text, longer text as a `.txt` file.
- Both: the cache keeps superseded items only if an app already opened them, nothing past 24 hours,
  at most 2 GB, and is deleted by Clear activity and Forget device. Never logged or in diagnostics.
- The stream shows "Copied image from Personal Mac (2.1 MB)", "Pasted video.mp4 from OnePlus 11
  (340 MB)", "Copied 3 files"; with previews off, no file names.

The Mac's optional notification history (Settings > Phone > Notifications, off by default) is a different
thing and stays separate: it keeps forwarded notifications with their titles and text so you
can read them later in the Alerts window, while the stream only says that "4 WhatsApp alerts" arrived.

The About section in Settings on both apps says "Built on Bridgey by Semyon Mikhailov" and
links to the original project. Keep it, and keep `LICENSE`.

### Automatic clipboard, and why it is not fully automatic from the phone

Automatic clipboard ("Copy on one device, paste on the other.") is on by default, reusing the
existing `clipboard.update`/`clipboard.rich` messages and acks, so it works with upstream peers too.

**Why can't copying on the phone sync automatically like OnePlus O+ Connect or Microsoft Phone
Link?** Since Android 10, an app can read the clipboard only while it is on screen, or if it is
the keyboard ([Android 10 clipboard changes](https://developer.android.com/about/versions/10/privacy/changes#clipboard-data)).
O+ Connect and Phone Link are system or phone-maker partner apps: they hold
`READ_CLIPBOARD_IN_BACKGROUND`, which only apps signed by the phone maker can get. ADB cannot
grant it, and an app installed from a download cannot hold it. So Bridgey does the most that is
allowed:

- Mac to phone is always automatic (writing the clipboard is allowed in the background).
- Phone to Mac is automatic while Bridgey is open, otherwise one tap on "Send copied item" in the
  notification or on the Quick Settings tile.
- "Send copied item" sends only what was copied. The smaller button beside it in the notification sends the
  newest screenshot or screen recording on the phone, at any age: a screenshot as an image offer (as a file to a
  device that takes no images), a recording as a normal file transfer. It asks for photos and videos on its first
  tap (`READ_MEDIA_IMAGES`, `READ_MEDIA_VIDEO`; selected photos only cannot see new ones).
- The optional "Background clipboard (advanced)", in the phone's hidden developer menu, uses the same one-time ADB setup as
  [KDE Connect](https://userbase.kde.org/KDEConnect) (it grants READ_LOGS, reading system logs),
  and is off by default.

Skip rules apply in both directions: never send sensitive or empty content (or text over 32 KiB without Copy images and files), and never
re-send identical content (a per-device hash also stops a clip written because the Mac sent it from
bouncing back). Automatic and manual moves are both recorded in the activity stream, marked
"Automatic", and respect the previews switch.

### Remote control (draft protocol)

The phone can be a touchpad, keyboard and presentation remote for a Mac, through the draft
`remote_input_draft1` messages in `docs/protocol.md` (with its security review). It is off on both
sides until turned on, and only works between two edition devices.

- **Mac:** Settings > Control > Remote control turns it on for this Mac; each phone then needs its own
  "Allow remote control" (in that card, or Settings > Devices > [phone]). Bridgey asks macOS for
  Accessibility only when remote control first becomes usable (on, and a phone allowed), and
  explains why; sessions are refused while Accessibility is missing. During a session the menu-bar
  icon changes and a pill at the top of the screen says "OnePlus 11 is controlling this Mac" with
  Stop; Control-Option-Escape also stops it. The pill and the laser dot stay above full-screen
  slideshows. The session log (`remote-control-audit.json` in
  `~/Library/Application Support/in.roundrobin.bridgey`, `0600`, 30 days, at most 500 entries,
  Clear in the pane) records device, start, end, the reason and how many moves, clicks, keys and
  slide actions there were. Never typed text, key names or positions.
- **Android:** Settings > Control > Remote control turns it on for this phone (pointer speed, and volume
  keys for slides, off by default). A Mac that allows it gets "Remote control" on its device page
  and a launcher quick action ("Control Personal Mac"). The screen has a touchpad (one finger moves,
  tap clicks, two-finger tap right-clicks, two fingers scroll, touch and hold then move drags), a
  keyboard with the allowed special keys and a text field, and a slides remote (Previous, Next,
  Start, Black screen, End, and a laser pad). The screen stays on while it is open; leaving it,
  turning the screen off or losing the connection ends the session. Coming back starts it again while
  the Mac still allows this phone; after Stop on either end it shows Start again. Turning the phone
  keeps the session.
- **Keys:** named keys only, with Shift. The shortcuts are "Previous app" (Command-Tab), Copy and
  Paste; the Mac picks their keys, and the phone shows Copy and Paste only for a Mac that takes them
  (`remote_edit_draft1`). Start
  maps to the frontmost app: Keynote Option-Command-P, PowerPoint and Google Slides Command-Return,
  anything else Control-Command-F. Next and previous are Page Down and Page Up, like clickers.
- **Accessibility after updates:** macOS records the app's code requirement with the grant. Whether
  it still honours the grant after an ad-hoc signed update is not tested yet (see the device test
  plan in `docs/testing-remote-input.md`). If it does not, sessions are refused with
  `permission_required`, the pane shows the grant as needed with Open System Settings, and
  Bridgey has to be switched off and on again in that list.

### Phone screen on the Mac (draft protocol, prototype)

The Mac can show the phone's screen in a window, view only, through the draft `screen_draft1`
(protocol and security review in `docs/protocol.md`; transport, pacing and measurements in
[screen-sharing.md](screen-sharing.md)). Off on both sides until turned on.

- **Android:** Settings > Control > Share screen with other devices (one row per device). Start from the Mac's device page (Share screen), the Share screen Quick Settings tile,
  or the "MacBook Air wants to see your screen" notification with Share and Not now. Android's own
  dialog asks every time. While it runs: "Your screen is being shared with MacBook Air" with Stop;
  locking the phone stops it.
- **Mac:** Settings > Control > Phone screen > Show phone screens. Show Screen is in the phone's menu in
  the panel. The window keeps the phone's shape, follows rotation, shows latency, Mb/s and
  frames a second, and closing it stops the share. Nothing is recorded; Save screenshot keeps one picture.
- **Control** from the Mac: see "The Mac controls the phone" below.

### The Mac controls the phone (draft protocol)

Inside a phone screen window, the Mac can tap, drag, scroll and type on the phone and press Back, Home and
Recents, through the draft `phone_control_draft1` (protocol and security review in `docs/protocol.md`;
measurements in [screen-sharing.md](screen-sharing.md)). It uses the shared contract in
[screen-control-core.md](screen-control-core.md) with the phone as the input host.

- **Android:** Settings > Control > Share screen with other devices holds Unattended access (on by default), Let other
  devices control this phone, and one row per device. A Mac on Default follows the switch (Allow without asking while it is on); each Mac can instead be
  Not shared, View only, Ask each time or Allow without asking. Raising a Mac's choice or turning the switch on is refused
  while a Mac controls the phone. Servers never get access. A Mac allowed without asking sees
  the phone without Bridgey's question; with nobody to approve video it gets accessibility screenshots,
  about 3 a second (Android 11 and later, [screen-sharing.md](screen-sharing.md)), with Use video in the
  notification. Android needs Bridgey control, an accessibility service, turned on in its accessibility
  settings (on Android 13 and later, an APK installed from a file first needs Allow restricted settings in
  App info). It never reads window content. A share with a Mac that may control the phone captures the
  whole display.
  Ask each time shows "MacBook Air wants to control this phone" with Allow and Don't allow. While a Mac
  controls the phone, a bar at the top says "MacBook Air is controlling this phone" with Stop, and the
  sharing notification has Stop control. Typing needs Android 13 or later. Not in the Play build.
- **Mac:** Control in the bar under the phone's picture (nothing to turn on beyond Show phone screens).
  A click is a tap, a drag is a swipe, a right click is a long press, scrolling and pinching work on a
  trackpad, typing goes to the focused field, Command-V types the Mac's clipboard text, and Back, Home and
  Recents are in the bar. Stop control keeps the picture.

### Mac screen on the phone (draft protocol)

The phone can show a Mac's screen, and control it when the Mac allows that, through the draft
`screen_control_draft1` (protocol and security review in `docs/protocol.md`; measurements in
[screen-sharing.md](screen-sharing.md)). It uses the shared screen and control contract in
[screen-control-core.md](screen-control-core.md).

- **Mac:** Settings > Control > This Mac's screen. Unattended access is on by default: a phone on
  Default sees this Mac without asking; each phone can instead be Off, Ask each time or Allow without
  asking (also on Settings > Devices > the phone). Servers are not listed and never get access. Screen to share picks the
  display. macOS asks for Screen Recording when you allow a phone or turn Unattended access on in Settings,
  never because a phone asked; until then a phone hears that Screen Recording is needed. While a phone watches, the pill at the top of the screen says "Pixel 9 is viewing this
  screen" (or "viewing and controlling") with Stop; Control-Option-Escape stops it too. Locking the
  Mac stops it. Grants and the switch stay on this Mac: they never sync, and a phone that pairs again
  starts on Default.
- **Android:** Settings > Control > See Mac screens, then See screen on the Mac's device page.
  Control appears under the picture when the Mac allows remote control for this phone: a tap clicks
  where it lands, two fingers scroll or right-click, touch and hold drags, and Keyboard types. A pinch
  zooms the picture, and a drag moves it while only viewing. With the phone on its side the picture has
  the whole screen; the corner button, or a tap while viewing, shows the controls. Stop,
  leaving the screen or a disconnect ends it; nothing starts again until you ask.

### Codes from text messages (draft protocol)

When a one-time code arrives by SMS, the Mac can show it as "Code 482913 from HDFC Bank" with
**Copy code**, instead of the plain mirrored notification. The messages are the draft
`sms_codes_draft1` in `docs/protocol.md`.

- **Codes from email** ([codes-from-email.md](codes-from-email.md), draft `email_codes_draft1`):
  "Also read codes in email" on both apps, on whenever Codes from messages is on. The phone adds the
  preview of Gmail, Outlook, Proton Mail and Spark notifications (at most 600 characters, only when
  it looks like a code); the Mac reads it with the model on this Mac only, never the cloud, after a
  stricter check that needs a code word and turns away promo codes. Codes are listed newest first by
  the phone's post time with their age; the same code by SMS and email, or from two mail apps, is one
  card; a newer code from the same service marks the older one "Older, replaced".
- **Mac, Settings > Phone > Codes from messages:** "Show codes from text messages" is off
  by default. Only an SMS that looks like it has a code (from the phone's default SMS app, not
  hidden by Android) is read. **Read codes** picks the engine:
  - **On this Mac (private)**, the default: a fine-tuned Gemma 3 270M (GGUF Q4_K_M, 253 MB) runs
    in the app through llama.cpp with Metal, so the message never leaves the Mac. About 0.06 s
    per message (median, M4); the model loads on the first code message and unloads after 15 idle
    minutes. It is downloaded once, on first use (see "On-device code model" below).
  - **Cloud (Cloudflare)**, opt-in with its own warning: the text goes to the relay
    `services/otp-proxy` (a Cloudflare Worker on the Round Robin account, address in
    `rr-edition.properties` `OTP_PROXY_URL`), which asks Cloudflare Workers AI (Llama 3.2 3B). No
    API key ships in either app; the relay keeps no copy, logs nothing and rate-limits per install
    (a random id), per address and in total. A Mac that had turned codes on before the choice
    existed keeps the cloud until the user picks again.

  Both engines answer the same way and go through the same guard: the code must appear in the
  message as a whole token (or as digit groups of 3 or more, such as "482 913"), with 4 to 8
  letters or digits and a digit in every part; "5 min me" or a date such as 30-10-26 is refused.
  Otherwise, or after 2 seconds, the plain notification shows.
- **Copying:** the banner's Copy code button, a click on the banner, or the panel's code card (ten
  minutes). The copy is marked concealed and transient (clipboard managers and Automatic clipboard
  skip it), stays on this Mac (no Universal Clipboard), and is cleared after 60 seconds unless
  something else was copied since; Bridgey compares change counts and never reads the clipboard.
  "Copy automatically" (off by default) copies a new code only when the Mac is unlocked and was
  used in the last two minutes.
- **Floating Copy code card (Mac, 2026-10-31):** the banner is gone after a few seconds, so a new code
  also shows on a small card at the top right with the code, where it came from and a large Copy code
  button. It stays 60 seconds, or until the code is copied (it shows "Copied" for a moment) or the card
  is closed; a newer code replaces it and starts the 60 seconds again. It never takes focus (a
  non-activating panel), closes through the shared window close path, closes at once when the screen
  locks or sleeps, and is hidden from screenshots and screen sharing. Esc closes it while it has
  keyboard focus. Settings > Phone > Codes from messages > "Keep the copy button on screen for": 60 seconds
  (default), 30 seconds, or Only the notification (no card). The setting is `settings.codes.float`,
  stays on that Mac and is not synced. The notification keeps its normal level: Time Sensitive needs a
  restricted entitlement from a provisioning profile that these builds do not have. The phone posts no
  Copy code notification of its own, so Android is unchanged.
- **Privacy:** codes and message text are never logged on either side, whatever Settings > Privacy
  > Logging says (SMS-app notifications log without title and text). Notification history, when on,
  keeps "Sent a one-time code" for a code message, never the code. Diagnostics record only the
  outcome (found, none, timeout, rate limited, unavailable, model missing). llama.cpp's own log is
  switched off.
- **Code access (Android 15 and later):** Android hides the text of notifications it thinks hold a
  code from notification readers it does not trust. Settings > Notifications and calls > Codes from messages on the phone shows
  "Code access: allowed / hidden by Android / not linked" (the Mac shows the same for the selected
  phone). **Link this phone to the Mac** (on the phone, or from the Mac, which sends the phone a
  notification to tap) has the Mac advertise over Bluetooth for a minute, Android's own dialog finds
  it, and one Allow creates a Companion Device Manager association; Bridgey then reconnects its
  notification access. The fallback is the one-time command
  `adb shell cmd appops set --user 0 in.roundrobin.bridgey RECEIVE_SENSITIVE_NOTIFICATIONS allow`,
  shown with Copy on the phone. Removing the link in Android settings may also turn off Bridgey's
  notification access. The Mac asks for Bluetooth permission the first time it advertises.
- **Code reader test (Phase 0, beta and nightly only):** Settings > App > About, tap the version 7 times,
  Performance test, Code reader test. It reads the last 500, 2,000 or 5,000 SMS on the phone into
  memory, runs the pattern baseline and, only if "Send code-like test messages to the cloud
  provider" is ticked (off by default), the relay on up to 120 code-like messages (every one the
  pattern flagged first). Disagreements and a random audit of 20 agreed "code" and 20 agreed "no
  code" messages are shown one at a time to confirm (screenshots blocked). The report has totals
  only (right, wrong, missed, false alarms, latency, by script and sender kind, how many SMS
  notifications Android hid during the test) and exports as JSON without any message, code or
  sender. The test itself is only in non-stable builds. It uses the `READ_SMS` declaration that
  Text messages brought to every build (below), asks for it only at Start, and when the test ends
  asks Android to drop it at the next restart (Restart Bridgey button), with the manual path shown,
  unless Text messages is on for a Mac.

### Text messages (draft protocol)

Rahul, 2026-10-27, on the v0.9 "SMS conversations evaluation": "Worth it. I want to be able to
reply directly from notifications. And then something pushbullet here maybe?" The wire format is
the draft `sms_draft1` in `docs/protocol.md`; the permission and Play position is in
[sms-call-policy.md](sms-call-policy.md).

- **Off until chosen, on both devices.** Phone: Settings > Notifications and calls > Text messages (or the Text messages
  bundle and question in setup), per Mac like the other features. Mac: Settings > Phone > Text
  messages. The phone asks for SMS, contacts and, on dual-SIM phones, phone
  state on the Permissions page only when the feature is turned on; refusing SMS leaves it off. On
  Android 15 and later, with notifications on too, the same page asks for the phone-to-Mac link that
  Codes from messages uses ("Lets Bridgey see who sent a text, so replies go to the right
  conversation"); one link serves both, and a phone that already has it is not asked again.
  "Send replies as SMS" is off for everyone (Rahul, 2026-10-27).
- **Reply from the notification.** Every text message notification on the Mac gets one Reply field.
  The phone sends the reply through the messaging app's own reply when it has one (RCS and chat
  features keep working), otherwise as an SMS from the SIM the conversation last used. "Send replies
  as SMS" on the phone always uses SMS, for messaging apps whose reply does not send.
- **Messages window on the Mac.** Conversation list with search, unread marks and the SIM on
  dual-SIM phones; a conversation with day separators, delivery status (sending, sent, delivered,
  failed with Retry) and MMS images (read only, fetched when shown); a composer with a SIM picker;
  New message to a contact (searched on the phone) or a number. Group conversations are read only
  on the Mac. A message that looks like it has a one-time code offers Copy code, read with the
  engine chosen under Codes from messages.
- **Efficient sync.** A new Mac starts from the phone's newest message and loads only the newest
  conversations; older conversations and messages load when scrolled to. After that it asks only
  for messages newer than its cursor, when the phone says something changed (at most every 2
  seconds). Pages stay under 40 KiB.
- **Privacy.** Nothing leaves the paired devices. The Mac's cache (200 conversations, 200 messages
  each, per phone) is a 0600 file in Application Support, or memory only if "Keep conversations on
  this Mac" is off; images stay in memory. It is deleted when Text messages is turned off on either
  device, when the phone is forgotten and from Reset. Bodies, numbers and names are never logged.

### Calls window (draft protocol)

Rahul, 2026-10-27: a Mac Calls window with a dialer keypad, contact search synced from the phone,
recent calls and SIM choice; each contact gets Call plus WhatsApp voice and video; opt-in; call audio
stays on the phone. Wire format: `dialer_draft1` in `docs/protocol.md`; permissions and Play position
in [sms-call-policy.md](sms-call-policy.md).

- **Off until chosen, per device on both sides.** Phone: Settings > Notifications and calls > Calls > Calls window, then each
  computer under "Devices that can call" (or its device page). Mac: Settings > Phone > Calls window, then each
  phone, or Turn On in the window itself. The phone asks for Phone, Contacts and Call history only
  when the window is turned on. Protocol 2 only; agent devices never get it.
- **Keyboard first.** Type digits or a name; the arrows move through the list; Return calls;
  Option-Return is a WhatsApp call and Shift-Option-Return a WhatsApp video call; Command-1 and
  Command-2 pick the SIM; Escape clears, then closes. Opens from the menu bar panel and Settings.
- **Defaults you can change (Mac, Settings > Phone > Calls window):** Call from (Ask each time, SIM 1,
  SIM 2; Ask each time by default, and a phone with one SIM never asks), Show WhatsApp calls (on),
  Recent calls (last 10, 20 or 50; 20). Phone: Ask on this phone first (off).
- **Never silent on the phone.** Every call from a Mac opens the phone's call screen or waits for a
  tap on a notification, and is an entry in the activity stream. Emergency numbers are refused.
- **Privacy.** Contacts and recent calls are read when the Mac asks and kept on the Mac in memory only.
  Names and numbers are never logged.
- **Play build.** Keypad and SIM choice only (no contacts or call history), see the policy note.
- Settings sync does not carry the Calls window switch: it needs each device's own permission anyway.

### Settings search

Command-F on the Mac, the search button on Android's Settings home. Results are grouped by page; choosing one
opens the page scrolled to the row, which pulses (a steady tint when motion is reduced). The rows live in
`SettingsSearchRegistry` on each app; drift tests render every page and fail when a drawn row has no entry, an
entry is not drawn, a page draws one title twice, or a row hidden while its feature is off names no switch to
show instead (`revealedBy`).

Live check, 2026-11-26: the release-minified stress APK on the bridgey-api36 emulator, paired with a throwaway Mac
test instance on the personal Mac. The Mac window was driven by the instance's own test hooks
(`SettingsTestHooks.swift`: keys posted to the app's event queue, the window drawn to a PNG); the screen was locked,
so no real keyboard or mouse was used. Screenshots are in PA `outputs/bridgey/settings-search/`.

- **Queries.** Typos (clipbaord, notifcations, interupted, relya, contrl), synonyms (otp, 2fa, relay, hotspot,
  dnd, vnc, remote desktop), Russian (одноразовый код, буфер обмена, экран, управление телефоном, продолжать,
  расширение, сброс) and every row added since 4 November (resume, browser extensions, screen viewing and
  control, the Calls window) found their rows. LAN first, the Transfers window and Cloudflare have no settings
  of their own; Cloudflare finds the cloud code reader.
- **Fixed.** Android: the page did not scroll to a row inside a partly visible group (Privacy > Clear logs);
  back from a result lost the query; a hidden row's result landed on nothing (now its switch pulses); each
  Mac's rows on Calls and Remote control had no entries, and its phone control rows all pulsed together. Mac:
  rows below the fold stayed out of view when the scroll animation could not run; the Calls window switch
  pulsed twice. Both: day and result headings were tracked capitals.
- **Keyboard on the Mac.** Command-F takes the field back from anywhere in the window; Up and Down move
  through results (clamped, the list follows on a 139-row result); Return opens the row centred in the pane, or
  as far as the pane scrolls; Escape clears and keeps the field focused. With macOS keyboard navigation off,
  Tab stays in the field, as no other text field is on the panes.
- **Not checked.** TalkBack speech itself (the accessibility tree has the labels: the field, Back, Clear search,
  and each result read as title and path); full keyboard access on the Mac; the animated scroll on an unlocked
  Mac screen; a real phone.

### On-device code model

- **Where it comes from:** the fixed GitHub release `models` (prerelease, never "latest") on
  `round-robin-solutions/bridgey` holds `otp-model.json` (the manifest), the model files
  `bridgey-otp-v<N>.gguf`, `NOTICE`, the Gemma Terms of Use and Prohibited Use Policy, and
  Bridgey's model terms. The manifest gives version, URL, size, SHA-256, the licence links and a
  terms version. The app ships the manifest it was built with (`macos/Resources/otp-model.json`)
  and reads `rr-edition.properties` `OTP_MODEL_MANIFEST_URL` (at most every six hours, when the
  Codes card opens); a higher version is offered as **Update** without an app update. Model URLs
  must start with `UPDATE_ASSET_URL_PREFIX`.
- **Before the download:** a sheet says what it does, that it runs on this Mac and nothing leaves
  it, the exact size ("253 MB, one time") and that this is normal for an on-device model, the free
  space, and "Wi-Fi recommended". The Download button needs a tick accepting the Gemma Terms of
  Use, the Gemma Prohibited Use Policy and Bridgey's model terms (all linked) and enough space
  (size plus 100 MB). Each acceptance is kept in the app's preferences
  (`settings.codes.model.acceptance`: date, model version, terms version); an update under the same
  terms version does not ask again.
- **Download:** progress with MB of MB, speed and time left, Pause, Resume and Cancel, in Settings
  and as a card in the menu-bar panel. It resumes with an HTTP Range request after a pause, a lost
  connection (on its own when the network returns) or an app restart (`Models/download.json` keeps
  the state; a download the user paused stays paused). The SHA-256 is checked at the end; a damaged
  file is fetched once more before Bridgey says so. Errors are plain: no space, offline, damaged,
  server.
- **After:** "Code model ready" with **Test** (reads a synthetic message and shows the code and the
  time) and **Remove** (deletes the file and turns codes off while On this Mac is chosen). Right
  after a download Bridgey reads three synthetic messages once, so the one-time Metal shader
  compile (several seconds on a Mac's first run; macOS keeps the result) never delays a real code.
- **Storage:** `~/Library/Application Support/in.roundrobin.bridgey/Models/` (owner only, excluded
  from backups).
- **Licence:** the app code stays MIT. The model is a Model Derivative of Gemma, so it ships under
  the Gemma Terms of Use: `NOTICE` and `licences/` in the repository, the same texts in the app
  (Settings > App > About > Licences) and on the `models` release, and Bridgey's model terms
  (`licences/BRIDGEY-MODEL-TERMS.txt`) pass on Google's use restrictions as a condition of use.
  llama.cpp (b11899, MIT) is a SwiftPM binary target; `build-app.sh` embeds it, thins it to the
  app's architectures and signs it. It is built for macOS 13.3 and later; on older systems On this
  Mac shows as not available.
- **Published:** model version 1 is `bridgey-otp-v1.gguf` (253,115,744 bytes, SHA-256
  `69fe14b205ecaebbd1fa5d167f48a25c687b493341ff92476ca163a2ea12390f`) at
  https://github.com/round-robin-solutions/bridgey/releases/tag/models. Its GGUF metadata
  (`general.name`, `general.description`) states that Round Robin modified it; the weights are the
  research model v3 unchanged.
- **Publishing a new model:** stamp the modification notice into the GGUF metadata, upload `bridgey-otp-v<N>.gguf` to the `models` release, then replace
  `otp-model.json` with the new version, size and SHA-256, and update `macos/Resources/otp-model.json`
  for the next app build. Training data, evals and the decision rule are in Round Robin's research
  notes (`outputs/bridgey/research/otp-tiny-model/`).

## Versions

The edition has its own semver from 1.0 (Rahul, 15 November 2026). It no longer carries the upstream
version; the upstream base is in `EDITION_UPSTREAM_BASE` and shows in About and the README.

- **Version name**: `1.0.0` for Stable, `1.0.0-beta.2` for Beta, `1.0.0-nightly.20261116` for Nightly.
  Betas and nightlies carry the number of the stable release they lead to (`EDITION_NEXT_VERSION`).
  After a stable release, new features take the next minor version (1.1.0) and fixes the next patch
  (1.0.1).
- **Tags**: `v1.0.0-beta.2` and `v1.0.0`, made by `scripts/rr/cut-release.py` (see [Releasing](#releasing)).
  Nightly tags are one per build, `nightly-YYYYMMDD.HHMM` (the UTC minute of the build, the same minute as
  the build number). Several nightlies a day share the version name `...-nightly.YYYYMMDD`; the build
  number tells them apart and orders them.
- **What people see**: a short label, "1.0 Beta 2", "1.0", "1.0.1", "1.1 Nightly 16 Nov", next to updates,
  in Settings and in What's new. About shows the full version and the build, "1.0.0-beta.2 (263201200)".
  `VersionNames` in `UpdateLogic.kt` and `UpdateLogic.swift` make the labels; `scripts/rr/versions.py` has the
  same rules for the release scripts.
- **Build number** (Android `versionCode`, macOS `CFBundleVersion`): the UTC build time as
  `YYDDDHHMM` (two-digit year, day of year, hour, minute). 25 October 2026 13:15 UTC is
  `262981315`. It grows with time on every channel, so one number orders all builds, and it
  stays below Android's limit of 2,100,000,000 until 2099. Updaters compare only this number.
- Local builds (Android Studio, `swift run`, `./build-app.sh`) are `<next>-dev` with build 1,
  so any published build counts as newer.
- **Before 1.0** the names were `0.11.0-rr.1`, `0.11.0-rr.1-beta.3` and `0.10.0-rr.1-nightly.20261108`: the
  upstream roadmap milestone the release contained and a Round Robin count. Those tags and releases stay as they are, and every parser still
  reads them.

The release script computes the version and build, and refuses to publish a build that is not newer than
the one already on that channel.

### From 0.11 Beta 3 to 1.0

Every device ran 0.11.0-rr.1 Beta 3 when the scheme changed. Its Android updater checks each feed's
`android.versionName` against the old pattern (`x.y.z-rr.N` with an optional `-beta.N` or `-nightly.YYYYMMDD`)
and quietly skips a feed that does not match, so a feed saying `1.0.0-beta.1` there would never be offered.
So the feeds carry two names:

- `version`: the real name (`1.0.0-beta.1`). 1.0 and later read this.
- `android.versionName` and `macos.shortVersion`: the old form of the same version, `-rr.1` after the
  numbers (`1.0.0-rr.1-beta.1`, `1.0.0-rr.1`, `1.0.0-rr.1-nightly.20261116`). Beta 3 reads these. It only
  shows that name; it checks the APK's package, `versionCode` and signing certificate, and installs by
  `versionCode`, so it installs the real 1.0 build. `rrrelease.py` refuses a feed whose old-form name is
  missing or does not match `version`.

No bridge release was needed. On the Mac, Sparkle reads the appcast, whose items carry the real name in
`sparkle:shortVersionString` and the build in `sparkle:version`; Sparkle compares only the build, so Beta 3
Macs take 1.0 builds as they are. The Mac app does not read the JSON feeds to update. While Beta 3 devices
remain, Update all may show the old-form name for them ("0.11.0-rr.1 Beta 3 > 1.0.0-rr.1 Beta 1"); that
ends once they are on 1.0. Tests for all of this: `Beta3CompatibilityTests` in
`scripts/rr/tests/test_rrrelease.py`, `aBeta3PhoneSeesAndInstallsThe1_0Releases` in `UpdateLogicTest.kt`
and `testABeta3ClientReadsThe1_0Feeds` in `UpdateLogicTests.swift`, each with a copy of Beta 3's parser.

Keep writing the old-form names until no supported build older than 1.0 is left; then the feeds can drop
them (and the parsers' legacy branch) in one change.

### Store versions

Google Play and the Mac App Store get plain numbers made from the same release:

| Release | GitHub, feeds, Homebrew | Google Play (`play` build) | Mac App Store (`build-store.sh`) |
| --- | --- | --- | --- |
| `1.0.0-beta.3`, build 263201200 | `1.0.0-beta.3` (263201200) | versionName `1.0.0`, versionCode 263201200 | CFBundleShortVersionString `1.0.0`, CFBundleVersion 263201200 |
| `1.0.0`, build 263241200 | `1.0.0` (263241200) | `1.0.0`, 263241200 | `1.0.0`, 263241200 |

Play needs a versionCode that grows with every upload (the build number does) and accepts any versionName;
the App Store needs up to three numbers in CFBundleShortVersionString and a CFBundleVersion that grows within
it. `android/app/build.gradle.kts` sets the Play versionName (`editionStoreVersionName`),
`scripts/rr/build-android-store.sh` checks it, and `macos/build-store.sh` and `scripts/rr/check-macos-store.py`
do the same for the App Store bundle. A beta goes to the store's own test track (Play internal or closed
testing, TestFlight) under the plain number.

## Channels and feeds

Each channel has a JSON feed, and macOS also has one Sparkle appcast. They are assets of a
fixed GitHub release with the tag `channels`, overwritten on each publish:

```
https://github.com/round-robin-solutions/bridgey/releases/download/channels/stable.json
https://github.com/round-robin-solutions/bridgey/releases/download/channels/beta.json
https://github.com/round-robin-solutions/bridgey/releases/download/channels/nightly.json
https://github.com/round-robin-solutions/bridgey/releases/download/channels/appcast.xml
```

Release downloads do not count against the GitHub API rate limit and need neither Pages nor
Actions. The `channels` release is a prerelease so it never becomes "latest".

A feed holds the newest release of its channel: `version`, `build`, `notesUrl`, `notes`, an
`android` entry (version name and code, APK URL, SHA-256, size, minimum SDK) and a `macos`
entry (version, build, minimum macOS, DMG and ZIP with URL, SHA-256 and size, and the
EdDSA signature of the ZIP). If a release skips a platform, the feed keeps that platform's
previous entry. A sample is in `scripts/rr/testdata/feed-sample/beta.json`.

How channels combine:

- Stable reads `stable.json`. Beta reads Stable and Beta. Nightly reads all three. The app
  offers the newest build that is newer than the installed one. So a Beta user also gets a
  Stable release when it is newer than the last beta.
- Switching to a more stable channel never downgrades. The app waits until that channel has
  a build newer than the installed one.
- The default channel is Stable.

### Android

- Checks when the app opens (at most every 15 minutes) and, while the connection service
  runs, at most once per 24 hours (a coroutine in the service; no WorkManager). With **Update all
  devices automatically** on, every 30 minutes on Beta and Nightly and every 6 hours on Stable, and
  also when the screen turns on or the network changes (at most once every 10 minutes).
- A background check that finds an update posts one "Update available" notification per
  version. Opening the app shows a dialog with the notes, **Install** and **Later**. Later
  hides the dialog for that version for 24 hours; Settings still offers it.
- Install downloads the APK over HTTPS into the app cache, checks size and SHA-256, checks the
  package name and version code, and checks that the APK is signed by exactly the same
  certificate as the installed app. Then it hands the file to `PackageInstaller`. On Android 12
  and later the session asks for "user action not required" and the app declares
  `UPDATE_PACKAGES_WITHOUT_USER_ACTION`, so an update that someone started (Install, or Update
  all on any paired device) finishes without a second tap where Android allows it. When Android
  still wants a tap, Bridgey shows its confirmation screen, or a "Tap to finish updating Bridgey"
  notification when the app is in the background. See [Update all](#update-all) for when
  Android skips the tap.
- Android asks once for "Install unknown apps" for Bridgey; the app explains this and opens the
  right settings page.
- Settings → Updates: channel, Check now, last checked, current version and channel.

### macOS

- Sparkle 2 (Swift Package Manager), one appcast with Sparkle channels: Stable items have no
  `<sparkle:channel>`, Beta items `beta`, Nightly items `nightly`. Beta allows `beta`;
  Nightly allows `beta` and `nightly`. Sparkle always considers the default (Stable) items
  too and never offers a build older than the installed `CFBundleVersion`.
- Updates are the ZIP, signed with EdDSA (`sparkle:edSignature`). The appcast keeps the newest
  5 Stable, 5 Beta and 10 Nightly items.
- Settings → Updates: channel, automatic checks (on by default, daily), **Update all devices
  automatically**, Check Now, version and last check. With that setting on, this Mac also checks
  quietly every 30 minutes on Beta and Nightly and every 6 hours on Stable, and on wake and network
  changes (at most once every 10 minutes); it needs automatic checks, so turning it on turns them on.
  A custom Sparkle user driver (`InAppUpdateDriver` in `AppUpdater.swift`)
  shows every step in the app instead of Sparkle's windows: update found (notes, Install,
  Later, Skip), download progress, preparing, ready (Restart to update), installing, plain
  errors, and "You're up to date" after Check Now. The Stream panel shows the same step as a
  live card.
- `build-app.sh` embeds `Sparkle.framework` in `Contents/Frameworks`, adds the
  `@executable_path/../Frameworks` rpath, and signs Sparkle's XPC services, `Autoupdate`,
  `Updater.app` and the framework before the app (no `--deep`).

- Update all and a request from a paired phone use the same driver: it downloads, then installs
  and relaunches without asking when a phone asked, and after a 10-second countdown with
  **Later** when you started it on this Mac.

**Signing.** We have no Apple Developer ID yet. Builds are ad-hoc signed with the designated
requirement `identifier "in.roundrobin.bridgey"`, or, with `release.sh --mac-sign`, signed with
the self-signed "Bridgey by Round Robin Code Signing" identity (requirement pins that
certificate). Pairing state is a private file, not the Keychain, so updates never ask for the
login password. Details and test results: [rr-mac-signing.md](rr-mac-signing.md). Sparkle's validator
(`SUUpdateValidator.m`, Sparkle 2.10) accepts an update when the EdDSA signature matches the
installed app's `SUPublicEDKey`, or when the Apple code signature matches. Ad-hoc apps count
as code signed, so every update must stay at least ad-hoc signed, and the EdDSA key is the
real trust anchor. Losing the private key means users must reinstall by hand. Sparkle removes
the quarantine flag from the update it installs, so Gatekeeper does not stop the updated app.
The first install from the DMG still needs right-click → Open (or System Settings → Privacy &
Security → Open Anyway).

### Update all

Each device tells the devices connected to it its version, channel and update state (draft
`updates_draft1`, [protocol.md](protocol.md#update-all-updates_draft1)). When any of them, or the
device you are using, has an update, **Update all** appears: on Android on the device home and in
Settings > App > Updates, on the Mac in the menu-bar panel and in Settings > App > Updates. "All" means the
devices connected to the one you use: from the phone, every connected Mac ("Updates this phone and 3
connected Macs"); from a Mac, every connected phone and every connected Mac it is paired with.

- **Preview.** Before it runs it lists each device with its version now and after, its channel,
  and every device it skips and why: not connected, "Update this one by hand" (upstream Bridgey,
  an older edition build, or a development build), updates from other devices turned off there,
  or a last update that did not apply. A device whose last check is more than an hour old shows
  "Newest Beta, if newer": it checks its own feed when asked.
- **Order.** Every connected device starts at once; the device you are using downloads meanwhile
  and installs last, after a 10-second countdown with **Later**, because it restarts.
- **Channels.** Each device stays on its own channel and reads its own feed. The request carries
  no version, URL or file, so it can never downgrade a device. If the devices are on different
  channels, the preview says so.
- **Progress.** Each device shows its step (starting, checking, downloading, installing,
  restarting). After 3 minutes on one device it says that device is taking longer than usual; a
  device that failed gets **Retry**. A device that restarts reconnects through the usual
  reconnect paths and reports its new version.
- **Didn't apply.** If a device starts again on its old build, it reports "Update didn't apply".
  Nothing installs that version again on its own, even when another device asks; Retry (a tap on
  that row) or updating on the device itself tries again.
- **Setting.** "Let paired devices start updates on this device" (Settings > App > Updates, on by
  default). Off: the device refuses and shows as skipped. Why it is on by default is in
  [SECURITY.md](../SECURITY.md#bridgey-by-round-robin-edition-update-all).

### Update all devices automatically

Rahul, 2026-10-29: "from now on, whenever you publish, also trigger update for all automatically."
**Update all devices automatically** (Settings > App > Updates on both apps, and setup's Updates answer)
runs Update all by itself when this device's own check finds a newer build on its channel: connected
devices first, this device last. Each device still updates from its own channel with its own
signature checks, and a device whose "Let paired devices start updates" is off is skipped as before.

- **Default.** On for Beta and Nightly, off for Stable. Until the person flips the switch the default
  follows the channel; their own choice then stays, whatever the channel. Existing installs keep the
  channel they picked. Setup: Steady turns it off, Early and Newest turn it on, and typing "update
  automatically" or "no automatic updates" sets it on its own. On the Mac it needs automatic checks.
  With settings sync on, a choice reaches the paired devices (`updates.auto_all`) and counts as
  their own choice too; a value that only follows the channel is never sent. Keep mine and Apply to
  all on it are choices as well.
- **Checks.** Every 30 minutes on Beta and Nightly and every 6 hours on Stable, plus on wake and on a
  network change, at most once every 10 minutes for those.
- **Waits for the person.** It does not start while any connected device reports a call (ringing or
  ongoing), a screen share, remote control, a file or folder transfer, a Phone files download, or
  setup or pairing going on (a code on screen, waiting for the other device to allow pairing, or Allow
  pairing on); it looks again every 5 minutes and adds "Waiting: call in progress" to
  the activity stream once per wait. A device asked by an automatic start refuses (`busy`) while its
  own person is busy. A call that starts during this device's countdown stops the countdown at once.
- **Notice and Later.** When the run starts, a short notice appears (Mac: a panel in the top-right
  corner that never takes focus; Android: a quiet notification) saying which devices go first; this
  device restarts after a 60-second countdown with **Later** and **Restart now**. Later puts this
  device's restart off for an hour; after three Laters for one build it waits until the Mac is idle
  (5 minutes without input), locked or its display sleeps, or the phone's screen is off while it
  charges. A device updated by another one's automatic run says "Started automatically by Work Mac".
- **One device starts.** When several devices find the same build, the one with the lowest device ID
  among the connected devices with the setting on starts the run; the others wait for its request and
  start their own after 15 minutes if it never came. That device also runs for a connected device
  with the setting on that reports a newer build. No device starts a run while one is going, or while
  it updates because another device asked. An automatic run asks devices that said "up to date" before
  the build was found to check again.
- **Honest.** The activity stream gets "Updated automatically to 1.0 Beta 2", "Waiting: call
  in progress", "Skipped Work Mac: updates from other devices are off", "Update started automatically
  by Work Mac" and "Automatic update didn't finish on ...". Settings > App > Updates shows what the setting is
  doing now (checking every 30 minutes, waiting, put off until, which device starts) and the last
  automatic run with its result.
- **Command line (Mac).** `"/Applications/Bridgey by Round Robin.app/Contents/MacOS/BridgeyMac" --update-all`
  is "check now, then Update all" for the person who publishes (see [releasing.md](releasing.md)). It
  hands the request to the running app over a Unix socket in the app's Application Support folder
  (folder 0700, socket 0600, and the caller's user checked again with `getpeereid`), starts the app
  first if it is not running, prints the plan and the result, and exits: 0 started, 3 up to date, 2
  blocked (a run is going, the Mac updates for another device, or someone is busy), 1 anything else.
  `--json` prints the answer lines as they come. It ignores the switch, Later and the lowest-ID rule,
  but never someone busy. The request names no URL or version.

**When Android installs without a tap** (AOSP `PackageInstallerSession`, Android 12 to 16): the
session asks for `USER_ACTION_NOT_REQUIRED`, the app declares `UPDATE_PACKAGES_WITHOUT_USER_ACTION`,
and the installer is the installer of record of the installed app or is updating itself. Bridgey
updates itself, so this holds from the first in-app update, not only after Bridgey becomes the
installer of record. The update must also target API 29 or higher on Android 12, 30 on 13, 31 on
14 and 33 on 15 and later; Bridgey targets 36. Android still asks when: "Install unknown apps" is
off for Bridgey (Bridgey shows a notification that opens the switch); on Android 14 and later
another app is the update owner of Bridgey (for example a store that claimed it); the same app was
updated silently less than 30 seconds earlier; or a phone maker adds its own install check
(unverified on OnePlus). In those cases the phone shows "Tap to finish updating Bridgey" and
reports "needs you", so the Mac shows "Waiting for you on OnePlus 11".

## Keys and secrets

| What | Where | Notes |
| --- | --- | --- |
| Android release keystore | rr-dev-1 `~/.config/bridgey-rr/rr-bridgey.jks`; vault note `Keychain/Bridgey by Round Robin` | Every APK must be signed with it, or updates fail the certificate check |
| Android passwords and alias | rr-dev-1 `~/.config/bridgey-rr/android-signing.env` (`ANDROID_STORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`); vault note | Gradle reads them from the environment of the build only |
| Sparkle EdDSA private key | rr-dev-1 `~/.config/bridgey-rr/sparkle_ed25519_private.key` (chmod 600); vault note | Base64 32-byte seed. Not in any Mac Keychain |
| macOS code signing identity (self-signed) | rr-dev-1 `~/.config/bridgey-rr/macos-codesign.p12` and `.p12.password` (chmod 600); vault note | Used only with `--mac-sign`. Piped to the Mac per build, imported into a throwaway keychain, then deleted |
| Sparkle EdDSA public key | `macos/Resources/Info.plist` `SUPublicEDKey` | Public |
| Android certificate SHA-256 | `rr-edition.properties` `ANDROID_CERT_SHA256` | Public; the build script checks it |

Never commit any of these, and never print them. `.gitignore` already blocks `*.jks`.

## Releasing

Releases build on our machines, not GitHub Actions: Android on rr-dev-1 (inside the shared
`iieon-slot` build queue) and the Mac app on an RR CI Mac (the work Mac; the personal Mac only as
a fallback). The Sparkle key stays on rr-dev-1, so signing happens there. RR CI runs them (see
below); by hand, `release.sh --mac-host` builds the Mac app over SSH instead (under
`/tmp/app-build-mac.lock`).

### With RR CI

The RR CI project `bridgey` (policy in `rbansal42/rr-ci` `examples/app_policies.py`) does this:

- **Checks** on pushes to `rr/main`, `main` and `fix/*` and on pull requests into them, forks
  included: `android` (lint, unit tests, debug APK on GitHub's Ubuntu runners), `macos`
  (`swift test -Xswiftc -warnings-as-errors` and `./build-app.sh` on macOS 15 runners) and
  `python` (`scripts/rr/tests`, where present). They run on GitHub-hosted runners without any
  secret and post `rr-ci/<task>` statuses.
- **Nightly** on every push to `rr/main`, once that revision's checks have passed. RR CI's
  `nightly-macos` job builds the Mac app on a Mac (`scripts/rr/ci-release-macos.sh nightly`) and
  hands it to `nightly` on rr-dev-1 (`scripts/rr/ci-release.sh nightly`), which builds Android,
  signs the appcast and publishes. Notes are the commit subjects since
  the previous nightly, beta or stable release (`scripts/rr/release-notes.sh`). RR CI builds one nightly at a time
  and only the newest revision: a queued nightly for an older revision is dropped when a newer
  push passes, and a revision that already has a beta or stable tag gets no nightly.
  `.github/workflows/rr-ci-nightly.yml` (GitHub-hosted, secrets in the `rr-ci-release`
  environment) is not in use: its last runs, on 26 Oct, failed to sign the APK.
- **Releases** from annotated tags on `rr/main`: `v1.0.0-beta.2` for Beta, `v1.0.0` for Stable (betas lead to
  `EDITION_NEXT_VERSION`); the tag message is the release notes. RR CI checks the tag is on `rr/main`
  before starting. `scripts/rr/ci-release.sh tag` checks the tag (annotated, on `rr/main`, pointing at the
  build) and runs `release.sh` with that version; `publish.sh` uses the existing tag. The Mac app
  comes from the `release-macos` job, as for nightlies; `ci-release.sh` refuses it unless it was built
  from the same revision with the same version and build number. RR CI starts the
  release task for tags matching the project's `release_tags` in rr-ci (`examples/app_policies.py`).

Make the tags with `scripts/rr/cut-release.py`. Without `--push` it only prints the plan, the tag message
and the changelog entry.

```sh
# A beta: the next number of EDITION_NEXT_VERSION (v1.0.0-beta.N) on the head of rr/main.
python3 scripts/rr/cut-release.py beta --notes-file notes.md --push

# Stable, only when Rahul says so: the newest published beta becomes v1.0.0, then
# EDITION_NEXT_VERSION moves to 1.1.0 (--next patch gives 1.0.1).
python3 scripts/rr/cut-release.py promote --push
```

**Promotion rebuilds the beta's commit as 1.0.0.** The tag goes on the exact commit of the beta (work merged
since then is not in it), and RR CI builds it with a new build number. Relabelling the beta's own files
would not work: a build carries its version inside it (the Android app's lab-only parts are switched off at
compile time in a stable build, and About, What's new and the Mac's CFBundleShortVersionString come from the
build), so the beta's APK and DMG on Stable would keep saying "1.0 Beta 3". Because the rebuild's build number
is newer, Beta users also move to "1.0" (the Beta channel reads the Stable feed too), and the Homebrew cask
moves to it. `--from v1.0.0-beta.2` promotes an older beta; `--notes-file` replaces the default notes (the
beta's notes, introduced as "The same code as 1.0 Beta 3, now on Stable").

**CHANGELOG.md** at the repository root lists every beta and stable release, newest first. `cut-release.py`
adds the entry (the notes, under "## 1.0 Beta 2 (1.0.0-beta.2), 16 November 2026") in a commit on `rr/main`.
A beta commits the entry and tags that commit, so RR CI verifies it once and, because it is tagged, builds
no nightly for it. A promotion tags the beta's own commit and then commits the entry with the next
`EDITION_NEXT_VERSION`; that commit is verified and becomes the first nightly of the next version. If a
release is abandoned, remove its entry by hand. Nightlies are not listed.

Write the notes for people: short, plain British English, what changed and where to find it.

The Releases page holds only published releases and the fixed `channels`, `models` and `cli-*` releases.
Test and QA builds stay where RR CI keeps them (`rrci artifact --attempt <id> --name <file>`) or in the task's
output folder; do not upload them as draft releases. (Twenty `ci-*` drafts from QA runs on 5 to 8 November
2026 were made that way by hand; the ones for merged work were deleted on 15 November.)

Failures of the nightly or a release reach Rahul on Telegram. Beta and stable releases run only on
rr-dev-1, where the keys are, and need `~/.config/bridgey-rr/github-token` there (a token with
write access to the fork's releases).

```sh
# Dry run into dist/<tag>/ (builds both apps, checksums, feeds, signed appcast; publishes nothing)
scripts/rr/release.sh nightly --mac-host personal
scripts/rr/release.sh beta --version 1.0.0-beta.1 --mac-host personal --notes-file notes.md
scripts/rr/release.sh stable --mac-host personal --notes-file notes.md

# Publish what the dry run produced (needs gh with write access; HEAD must be pushed)
scripts/rr/publish.sh dist/v1.0.0

# Or build and publish in one go
scripts/rr/release.sh stable --mac-host personal --notes-file notes.md --publish
```

Other options: `--skip-macos` / `--skip-android` (that platform's feed entry stays as it was),
`--macos-artifacts DIR` (use a DMG and ZIP built separately with
`scripts/rr/build-macos.sh`), `--apk FILE` (use an APK built separately with
`scripts/rr/build-android.sh`).

A release directory `dist/<tag>/` holds:

- `release/`: `Bridgey-RR-<version>-Android.apk`, `Bridgey-RR-<version>-macOS.dmg`,
  `Bridgey-RR-<version>-macOS.zip`, `Bridgey-RR-<version>-Android.sbom.cdx.json`,
  `Bridgey-RR-<version>-macOS.sbom.cdx.json`, `Bridgey-RR-<version>-provenance.json`, `SHA256SUMS`
  (which lists every file above)
- `channels/`: `<channel>.json` and `appcast.xml`, merged with what is already published
- `release.env`, `notes.md`

The SBOMs are CycloneDX 1.5 JSON. Android is parsed from Gradle's own
`:app:dependencies --configuration releaseRuntimeClasspath` report (`scripts/rr/android-deps.sh`, run by
`release.sh`; no build file changes, no plugin), plus the vendored BLAKE3 code. macOS is parsed from
`macos/Package.resolved`, the binary targets in `macos/Package.swift` (llama.cpp, with its SHA-256) and
the vendored BLAKE3 code, so it needs no Mac. The provenance file is an unsigned in-toto statement
(SLSA v1 shaped): git commit, describe and dirty flag, channel, version, build number and tag, the
builders and toolchains (Java, Gradle, Android Gradle Plugin, Kotlin; Swift and Xcode from the Mac), build
time, and the SHA-256 of every file above except itself and `SHA256SUMS`. `build-android.sh` and
`build-macos.sh` leave a `build-info` note (host, OS, tools) next to their output for it; where that note
does not travel (the hosted nightly uploads only the APK, DMG and ZIP) the provenance names the assembling
host and says so (`hostSource`). A failed Android dependency listing stops a beta or stable release; a
nightly goes out without the Android SBOM and a warning. Run one piece by hand with
`python3 scripts/rr/supplychain.py macos --version X --out sbom.json`.

`publish.sh` then:

1. verifies the directory again (`rrrelease.py verify`),
2. takes the channels lock (`scripts/rr/channels-lock.sh`), the git ref `refs/rr-ci/channels-lock` (creating a ref is atomic on
   GitHub; a lock older than 30 minutes is taken over), because nightlies publish from GitHub
   Actions and betas and stable from rr-dev-1, and every channel shares `appcast.xml`,
3. downloads the feeds as published now and re-merges this release into them
   (`rrrelease.py rebase`); if the channel already has a newer build it stops without publishing,
4. creates the GitHub release: Stable `v<version>` as a normal release marked latest; Beta
   `v<version>` and Nightly `nightly-YYYYMMDD.HHMM` as prereleases,
5. uploads `<channel>.json` and `appcast.xml` to the `channels` release with `--clobber`, only
   after the release assets exist,
6. for Nightly, deletes all but the newest 10 nightly releases and their tags, and releases the lock.

### Install channels: Homebrew cask and Obtainium

Besides the DMG and APK on the release page, there are two install routes. Neither changes how
releases are built.

- **Homebrew cask** `bridgey-rr` in the public tap
  [round-robin-solutions/homebrew-tap](https://github.com/round-robin-solutions/homebrew-tap)
  (`Casks/bridgey-rr.rb`). It pins one release by `version` and `sha256` of that release's DMG, sets
  `auto_updates true` (Sparkle updates the app) and clears the quarantine flag in `postflight_steps`
  because the app is ad-hoc signed. `scripts/rr/bump-cask.py` rewrites `version` and `sha256`, then
  clones the tap, commits and pushes (token from `GH_TOKEN`). `release.sh --publish` runs it after the
  release is out: always for Stable, for Beta only with `--bump-cask` (or `BRIDGEY_RR_BUMP_CASK=1`),
  never for Nightly. A failure prints a warning and leaves the release published; run it again with
  `python3 scripts/rr/bump-cask.py --tag v<version> --push`. It refuses to move the cask to an older
  version unless `--force` is given; the order runs across the 1.0 change (0.11.0-rr.1-beta.3 < 1.0.0-beta.1
  < 1.0.0). It also widens the cask's livecheck regex to the 1.0 tags the first time it runs. Until the
  first Stable release, the cask points at a Beta.
- **Obtainium** links, built by `scripts/rr/obtainium.py` as `obtainium://app/<URL-encoded JSON>` and,
  for README and website, through the redirect page
  `https://apps.obtainium.imranr.dev/redirect?r=...` (GitHub does not link custom schemes). The JSON is
  `{"id","url","author","name","additionalSettings"}` with `additionalSettings` as a JSON string: Stable
  `{"includePrereleases":false}`; Beta and Nightly `{"includePrereleases":true,"filterReleaseTitlesByRegEx":...}`
  where the regex matches the version at the end of our release titles (Beta: `1.0.0` or `1.0.0-beta.N`;
  Nightly adds `1.0.0-nightly.N`; titles from before 1.0 match too), which keeps the `channels`, `models` and
  `cli-*` releases out. Beta and Nightly entries added to Obtainium before 1.0 only know the `-rr.N` titles;
  re-adding from Settings > App > About fixes them, and Bridgey's own updater keeps those phones up to date anyway. The Android app builds the
  same links and must match this builder. Regenerate the links in `README.md`, `docs/user-guide.md`
  and `website/index.html` with `python3 scripts/rr/obtainium.py update README.md docs/user-guide.md website/index.html`;
  a test fails when they are out of date.

`cut-release.py promote` moves `EDITION_NEXT_VERSION` on after a Stable release (to the next minor version by
default).

Checks:

```sh
python3 -m unittest discover -s scripts/rr/tests            # generator, merge, signing, validation
python3 scripts/rr/rrrelease.py verify --dist dist/<tag>    # any release directory
# Feed parsers of both apps against a generated release directory:
BRIDGEY_RR_FEED_DIR=$PWD/dist/<tag>/channels ./gradlew :app:testDebugUnitTest --tests '*UpdateLogicTest*'   # in android/
BRIDGEY_RR_FEED_DIR=/path/to/dist/<tag>/channels swift test --filter UpdateLogicTests                       # in macos/
```

If the feed format changes, refresh the shared fixture with
`RR_UPDATE_FIXTURE=1 python3 -m unittest discover -s scripts/rr/tests` and update both parsers.

## Merging upstream

The edition keeps upstream's package names, file layout and design so merges stay cheap.

```sh
git fetch upstream
git merge upstream/main        # or a release tag such as v0.7.0
```

Expect conflicts only in the files the edition touches:

- `android/app/build.gradle.kts`: keep the edition block (properties, version from the
  environment, `buildConfig`, the `ANDROID_*` fallbacks); take upstream's dependency changes.
- `macos/Resources/Info.plist`: keep the edition id, names, URL name, Services label and the
  Sparkle keys; take upstream's new keys. Ignore upstream's version numbers (ours come from the
  release script).
- `macos/build-app.sh`, `macos/package-release.sh`, `macos/Package.swift`: keep the Sparkle
  embedding, signing order and edition names.
- `AndroidManifest.xml`, `MainActivity.kt`, `BridgeyApp.swift`: small hooks for the updater
  and the About section.
- `MacTrustRegistry.swift`, `Pairing.swift`, `NotificationHistory.swift`, `Discovery.swift`,
  `MediaController.swift`: identifiers now come from `Edition.swift`.

Edition-only files (no upstream conflicts): `rr-edition.properties`, `docs/rr-edition.md`,
`scripts/rr/`, `AppUpdater.kt`, `UpdateLogic.kt`, `UpdatesUi.kt`, `UpdateInstallReceiver.kt`,
`Edition.swift`, `AppUpdater.swift`, `UpdateLogic.swift`, `UpdateSettingsView.swift` and their
tests.

After a merge: search for new hardcoded `dev.bridgey` identifiers that store state (Keychain
services, support folders, task affinities, suites) and move them to the edition namespace;
then set `EDITION_UPSTREAM_BASE` to the upstream release the merge brings in (for example `0.7.0`).
`EDITION_NEXT_VERSION` stays the edition's own number.


### In development: smart device routing

The unreleased `rr/smart-device-routing` branch adds a phone-owned active-Mac notification choice, an explicit preferred fallback, quiet handling on other compatible Macs and visible destination lists for Attach and screen sharing, built on the share flow's device presence. The system share sheet stays the share flow's Send to device. Full behavior, compatibility limits and outstanding acceptance are in [smart device routing](smart-device-routing.md). This is not a released-feature or completed-roadmap claim.
