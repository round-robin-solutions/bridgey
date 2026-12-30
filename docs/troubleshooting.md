# Troubleshooting

First, check that both devices run the newest Bridgey: **Settings > App > Updates** on the phone, the Mac and Linux, or
**Settings > Updates** on Windows.

- [The devices do not find each other](#the-devices-do-not-find-each-other)
- [Pairing does not finish](#pairing-does-not-finish)
- [The phone disconnects when it sleeps](#the-phone-disconnects-when-it-sleeps)
- [Android blocks a permission](#android-blocks-a-permission)
- [Phone notifications do not appear](#phone-notifications-do-not-appear)
- [Copying on the phone does not reach the computer](#copying-on-the-phone-does-not-reach-the-computer)
- [No code appears for a text message](#no-code-appears-for-a-text-message)
- [The Mac will not open Bridgey](#the-mac-will-not-open-bridgey)
- [A Mac permission is missing](#a-mac-permission-is-missing)
- [Windows shows a warning](#windows-shows-a-warning)
- [Linux: the tray icon or the clipboard](#linux-the-tray-icon-or-the-clipboard)
- [Files do not arrive](#files-do-not-arrive)
- [Nothing connects away from home](#nothing-connects-away-from-home)
- [An update does not install](#an-update-does-not-install)
- [Report a problem](#report-a-problem)

## The devices do not find each other

1. Check that Bridgey is open on both and that both are on the same Wi-Fi. Guest, hotel and office networks often stop devices
   from seeing each other.
2. Look again: **Look for devices again** on the phone's home screen, or the round arrow at the top of the Mac's panel. For a
   paired device, use **Retry now**. If you chose **Disconnect** earlier, choose **Connect**.
3. Allow Bridgey on the computer's network:
   - **Mac:** System Settings > Privacy & Security > Local Network.
   - **Windows:** allow Bridgey through Windows Firewall on private networks, and check that Windows treats your Wi-Fi as a
     private network.
   - **Linux:** let devices on your network reach TCP port 42458, for example with `sudo ufw allow 42458/tcp`.
4. Turn off a VPN on either device and try again. Some VPNs block the local network.
5. Quit the original Bridgey if you have it on the same computer. Both use port 42458, so only one can run.

If the network blocks this and you have Tailscale, you can [pair through it](tailscale-setup.md) instead. Devices that are
already paired can also connect [away from home](user-guide.md#connect-away-from-home) while they are on different networks.

## Pairing does not finish

- **It waits for the other device.** Choose **Allow pairing** there. It stays allowed for two minutes.
- **The codes are different.** Do not confirm. Cancel on both, check that you chose the right device, and try again.
- **"runs an older Bridgey".** Both devices need version 0.10 or newer. The original Bridgey cannot pair with this one; see
  [compatibility](compatibility.md#pairing-with-other-bridgey-versions).
- **"has a new identity".** The other device was reset or reinstalled. **Forget** it on both, then pair again.
- **It refuses for a minute.** There were several tries in a row. Wait a minute.

## The phone disconnects when it sleeps

Phones close apps in the background to save battery. When that happens, notifications stop until you open Bridgey again.

1. On the phone, open **Settings > App > General** in Bridgey and choose **Allow** at **Stay connected while the phone sleeps**.
2. Follow the list for your phone on the same page, if there is one. OnePlus, Oppo, Realme, Xiaomi, Redmi, Poco, Samsung, Vivo,
   iQOO and Pixel phones have steps there.
3. On other phones, open Bridgey's page in Android's app settings and allow background activity or unrestricted battery use.
4. Do not swipe Bridgey away in the recent apps list. Some phones stop an app when you do.

A system update can undo these settings, so check them again if the problem comes back.
[Phone makers](compatibility.md#phone-makers-and-skins) has more on each brand.

## Android blocks a permission

On Android 13 and later, an app you installed from a file or a browser cannot turn on notification access or accessibility until
you allow it. Android says "Restricted setting" or the switch does nothing.

1. Try to turn the switch on once, so that Android blocks it.
2. Open Android's **Settings > Apps > Bridgey by Round Robin**.
3. Tap the three dots at the top right and choose **Allow restricted settings**.
4. Go back to Bridgey and allow the permission again.

## Phone notifications do not appear

Check these on the phone, in **Settings > Notifications and calls**:

- **Notification forwarding** is on. "Needs notification access" means Android has not allowed it yet.
- The app is chosen under **Notification apps**.
- If they stopped after an update, open Bridgey once. If that does not help, turn its notification access off and on in Android's
  settings.

Then check the computer:

- **Mac:** System Settings > Notifications allows Bridgey, and no Focus is on. In Bridgey, the app is not under **Muted apps** in
  **Settings > Phone > Notifications**.
- **Windows:** Do not disturb is off, and **Show as Windows notifications** is on in **Settings > Notifications**.
- **Linux:** **Desktop notifications** is on in **Settings > Phone**, and the app is not under **Apps without banners**.

With several computers, an alert shows on the one you are using. The others get it without a sound.

If they arrive only when you open the phone, see [the phone disconnects when it sleeps](#the-phone-disconnects-when-it-sleeps).

## Copying on the phone does not reach the computer

Android 10 and later let an app read the clipboard only while it is on screen, so Bridgey cannot see a copy you make in another app.
Tap **Send copied item** in Bridgey's notification or Quick Settings, or open Bridgey.

If that does not work either, check that **Clipboard** is on for both devices. Text over 32 KiB goes only to a Mac with **Copy
images and files** on; otherwise send it as a file.

Items a password manager marks as sensitive are never sent by themselves.

## No code appears for a text message

- **Codes from messages** is on at the computer, and the text's notification reaches it.
- On a Mac, the code model is downloaded, or Cloud is chosen. The model needs macOS 13.3 or later.
- On Android 15 and later, the phone shows **Code access: allowed** in **Settings > Notifications and calls > Codes from messages**.
  If it says hidden by Android or not linked, tap **Link to** your computer there. Turn on Bluetooth on both devices, and Location on
  the phone if Android finds nothing. Linking needs a Mac or a Windows PC.
- If linking does not work, the same page shows a command to run once from a computer with ADB.
- For codes on the phone itself, **Show codes on this phone** is on in the same place. With **Use Cloudflare for codes** off and no
  download under **Read codes on this phone**, only clearly worded messages in English and Russian give a code.
- With Cloud on (on the phone, **Use Cloudflare for codes**), the shared daily allowance may be used up. It starts again the next day. **On this Mac (private)** has no limit.

For an email account the Mac watches itself, see
[Codes from your email accounts](user-guide.md#codes-from-your-email-accounts) for what each status means.

## The Mac will not open Bridgey

A Mac blocks the app the first time if you installed it from the DMG, because it is not notarised by Apple. The steps depend on your
macOS version: [open it the first time](install.md#with-the-dmg).

If the app opens and closes at once, or macOS says it is not supported on this Mac, check the processor in **Apple menu > About This
Mac**. The app needs Apple silicon (M1 or later) and does not run on Intel Macs.

Bridgey has no Dock icon. Look for it in the menu bar; on a crowded menu bar it may be hidden behind the notch.

## A Mac permission is missing

**Settings > Privacy > Permissions** in Bridgey lists each one, with **Manage** to open the right page.

| What does not work | Allow Bridgey in System Settings > Privacy & Security |
| --- | --- |
| Finding or reaching other devices | Local Network |
| Remote control, Lock from the phone, pasting from Clipboard History | Accessibility |
| Seeing this Mac's screen on the phone | Screen & System Audio Recording |
| Linking a phone for codes | Bluetooth |
| Media controls for Music or Spotify, sending the current browser tab | Automation |

If a permission is on but the feature still says it needs it, switch it off and on again in that list. This can happen after an update.

## Windows shows a warning

"Windows protected your PC" appears because the setup file is not signed. Choose **More info**, then **Run anyway**. To be sure of the
file first, [check the download](install.md#check-a-download).

## Linux: the tray icon or the clipboard

- **No tray icon:** GNOME shows it only with the AppIndicator extension. Bridgey still runs; open it from your apps.
- **Copies do not sync in the background:** **Settings > Sharing > Clipboard** has a line, **On this desktop**, that says what your
  desktop allows. Where it works only with Bridgey in front, use **Send copied item**, and **Copy** on the notification for text that
  arrives.
- **Bridgey could not start:** another Bridgey is probably running and using the same port. Quit it first.

## Files do not arrive

- **Files** must be on for both devices.
- The other device needs enough free space.
- Files over 10 GB need version 1.0 or later on both sides.
- On Linux, folders cannot be sent or received yet.
- On the phone and the Mac, an interrupted file goes on by itself when the devices reconnect within 24 hours. Otherwise choose
  **Retry** or send it again; it continues from where it stopped.

If transfers are slow, look at how the devices are connected: click the device in the Mac's panel, or open its page on the phone and
choose **Connection**. **Same Wi-Fi** is the fastest. **Relay** is slower, because the traffic goes through a server.

## Nothing connects away from home

1. The devices must be paired already, and connected once on the same Wi-Fi with Connect away from home on, so that they can
   exchange the keys for it.
2. **Connect away from home** is on for both devices, and its **Status** says On or Online.
3. If the status says Round Robin's service can't be reached, the network probably blocks `connect.roundrobin.in` on port 443. Try
   mobile data or another network.
4. The computer is awake. Bridgey cannot wake a sleeping computer.
5. If only the phone drops, see [the phone disconnects when it sleeps](#the-phone-disconnects-when-it-sleeps).

## An update does not install

- **Android asks for permission:** allow Bridgey to install apps when it asks ("Install unknown apps").
- **"Update didn't apply":** Bridgey started again on the old version and will not retry by itself. Install the
  [latest release](https://github.com/round-robin-solutions/bridgey/releases/latest) over it by hand. Pairings and settings stay.
- **Android says the app conflicts with another package:** the installed app is signed with another key, for example a build you made
  yourself. Uninstall it first, then install the release and pair again.
- **A Mac stays on "Waiting":** automatic updates wait while you are on a call, sharing a screen or moving files on any of your
  devices.
- **"Update this one by hand":** Update all does not reach Windows, Linux or servers. Update on the computer itself.
- **Linux 1.0 AppImage:** it is not offered the new packages. Install the [.deb or .rpm](install.md#linux) once.

## Report a problem

Open an issue at [github.com/round-robin-solutions/bridgey/issues](https://github.com/round-robin-solutions/bridgey/issues). Say what
you did, what you expected and what happened, and add:

- the version of Bridgey on each device;
- your phone's model and Android version, or the computer and its system version;
- how the devices were connected (same Wi-Fi, Tailscale or away from home).

The diagnostics log helps with connection, pairing and transfer problems:

- **Phone:** **Settings > Privacy > Diagnostics**, then choose where to save or send the file.
- **Mac:** **Settings > Privacy > Export diagnostics**.
- **Windows:** there is no export yet. The app's own log is `bridgey.log` in `%LOCALAPPDATA%\Bridgey by Round Robin`.
- **Linux:** there is no log to export yet.
- **The `bridgey` command:** run `bridgey doctor`.

The phone's and the Mac's file has no clipboard text, notification text, file names, phone numbers or addresses, but it does have a short
part of each device's ID. `bridgey.log` and the output of `bridgey doctor` were not made for sharing: they can contain folder paths, device
names and network addresses. An issue is public, so open every file in a text editor first and take out what you do not want others to see.
[Diagnostics](diagnostics.md) lists what the export contains.

Never put clipboard text, notification text, codes, phone numbers or private file names in an issue.

If you found a security problem, do not open an issue. [Report it privately](../SECURITY.md).
