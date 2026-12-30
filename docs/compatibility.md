# Compatibility

What Bridgey by Round Robin runs on, and where it has been tried. Most of the testing so far is automated or on a few devices, so a
[report](#how-to-report-a-result) from yours helps, also when everything works.

- **Tried** means a person ran it on real hardware and it worked.
- **Emulator** means the signed release passed a scripted check on an Android emulator. It starts, sets up and lays out on that
  version. That says nothing about a phone maker's battery rules, Bluetooth or real Wi-Fi.
- **Automated tests only** means the tests pass on a build server and nobody has reported a real device.
- **Not tried** means there is no result. It should work unless this page says otherwise.

Last updated: 30 December 2026, for version 1.1.0 of the apps and 0.4.2 of the `bridgey` command.

## Matrix

### Android phones

Bridgey needs Android 8.0 or later and a 64-bit processor (arm64 or x86_64). It does not install on 32-bit phones.

| Android | Status | Details |
| --- | --- | --- |
| 8.0 | Emulator | A 0.10 build, October 2026 |
| 8.1, 9 | Not tried | |
| 10 | Emulator | A 0.10 build, October 2026 |
| 11 | Not tried | |
| 12 | Emulator | A 0.10 build, October 2026 |
| 12L | Not tried | |
| 13, 14, 15 | Emulator | A 0.10 build, October 2026 |
| 16 | Tried, and emulator | OnePlus 11 with OxygenOS: a 0.6 beta was checked, and newer builds ran on it without a written check. Emulator: the 1.0 betas and 1.1.0 Beta 2 start and open without a crash |

The emulator check covers setup, the home screen and every Settings page in portrait and landscape, then stops the app's process the way
Android would and opens it again. All seven versions passed, with no crash and no text off the screen.

### Macs

The app needs macOS 13.3 or later and Apple silicon (M1 or later).

| Mac | Status | Details |
| --- | --- | --- |
| Apple silicon, macOS 27 | Tried | An M4 Mac on macOS 27.0.1 with earlier versions. 1.1.0 runs on Apple silicon Macs, but their macOS version was not written down |
| Apple silicon, macOS 13 to 26 | Not tried | Automated tests run on macOS 15 |
| Intel | Does not run | The published app has no Intel code |

### Windows and Linux

| System | Status | Details |
| --- | --- | --- |
| Windows 10 (2004 or later) and 11, x64 | Automated tests only | Interface tests on a Windows build server, with a simulated phone. Nobody has recorded a check on a real PC |
| Windows 11, Arm64 | Not tried | The build succeeds |
| Ubuntu 24.04, x86_64 | Automated tests only | Interface tests under X11, sway and GNOME without a real screen |
| Ubuntu 24.04, aarch64 | Automated tests only | |
| Debian 13, Fedora 40 and later | Not tried | They have the library versions the packages need |
| openSUSE and others | Not tried | Needs glibc 2.39, GTK 4.14 and libadwaita 1.5 |
| Ubuntu 22.04, Debian 12 | Does not install | Their libraries are too old |

On Windows, notifications, the Bluetooth link for codes, media controls and connections through a relay have not been checked on real
hardware. On Linux, the clipboard has not been checked in a real GNOME session.

### The bridgey command

| System | Status | Details |
| --- | --- | --- |
| Linux, x86_64 | Tried | 0.4.2 on servers: files both ways, checksums matched |
| Linux, aarch64 | Not tried | The build succeeds |
| macOS, Apple silicon | Tried | 0.4.2, with files to and from Linux servers |
| macOS, Intel | Not tried | The download contains Intel code |

### Features that need more testing

These work in automated or emulator tests but have no recorded check on real devices:

- the browser extensions, started from an installed Bridgey in Chrome, Edge, Firefox, Brave or Arc;
- seeing and controlling a phone's screen, on phones from different makers;
- very large files (over 10 GB) over real Wi-Fi;
- the steps for restricted settings, on a phone where Android blocks the switch.

## Android versions

| Android | What differs on this version |
| --- | --- |
| 8.0 to 8.1 | Lowest supported version. |
| 9 | Diagnostics add the app standby bucket from here (see [diagnostics](diagnostics.md)). |
| 10 to 12L | Android 10 and later let an app read the clipboard only while it is on screen ([what to do](troubleshooting.md#copying-on-the-phone-does-not-reach-the-computer)). Photo and video access uses the older storage permission up to Android 12L. |
| 13 to 14 | Notification permission is a runtime prompt. Android 13 adds the sensitive-clip flag that Bridgey honours. "Keep Wi-Fi awake" applies to Android 13 and older only. Photo access has a "selected photos only" mode, which cannot see new screenshots. Apps installed from a file hit [restricted settings](#restricted-settings-android-13-and-later). |
| 15 | Android hides the text of notifications it thinks hold a code unless the phone is linked to a Mac or a Windows PC. |
| 16 | As Android 15. |

### Restricted settings (Android 13 and later)

An app installed from a file or a browser cannot turn on notification access or accessibility until you open its App info, tap the three
dots and choose **Allow restricted settings** ([Android Help](https://support.google.com/android/answer/12623953)). On some phones the three
dots show only after Android has blocked the switch once. Bridgey's setup shows the steps when it comes back from Android's screen without
the permission. See [Android blocks a permission](troubleshooting.md#android-blocks-a-permission).

## Pairing with other Bridgey versions

Since 0.10, Bridgey pairs only in a safer way, and older versions cannot pair with it.

| Other device runs | First pairing | Devices already paired |
| --- | --- | --- |
| Bridgey by Round Robin 0.10 or newer | Works | Works |
| Bridgey by Round Robin 0.9 or older | Refused in both directions. The 0.10 device says "Pixel 8 runs an older Bridgey. Update it to 0.10 or newer, then pair again." | Keep working until the pair has once connected on 0.10 on both sides; after that the pair stays on the 0.10 protocol |
| The original Bridgey | Refused, as for 0.9 | Keep working, as for 0.9 |
| A 0.10 device rolled back to 0.9 | Refused | Refused once the pair has connected on 0.10: forget and pair again after updating |

Why: the older pairing code can be forced to match by someone on the same Wi-Fi (see
[security-review-0.10.md](security-review-0.10.md)), so 0.10 does not offer it, even as an option.

## Phone makers and skins

Many phone makers stop apps in the background beyond Android's own rules. Only a OnePlus 11 has been tried. The rest of this table is what public
sources report. Bridgey shows steps for the phones marked in the last column, in **Settings > App > General**.

| Maker | Status | What stops Bridgey | In-app checklist |
| --- | --- | --- | --- |
| OnePlus (OxygenOS) | Tried on a OnePlus 11, Android 16 | Swiping from Recents can kill the app. Deep optimisation and Sleep standby optimisation (Battery, Battery optimisation, Advanced optimisation) cut the network while the phone sleeps. Firmware updates can reset the battery choice. A OnePlus 13 was reported to drop a notification listener and not rebind it. ([dontkillmyapp](https://dontkillmyapp.com/oneplus), [faceclaw #55](https://github.com/jimrandomh/faceclaw/pull/55)) | Auto launch, background activity, battery optimisation, and Deep and Sleep standby optimisation. Lock in Recents is not listed. |
| Samsung (One UI) | Not tried | Apps unused for about 3 days become Sleeping apps and 16 days Deep sleeping apps, with background work and notifications limited. Never sleeping apps exempts Bridgey. Samsung may re-add apps to the lists after an update. ([Samsung developers](https://developer.samsung.com/mobile/app-management.html), [dontkillmyapp](https://dontkillmyapp.com/samsung)) | Unrestricted battery, Put unused apps to sleep off, Never sleeping apps, and removing Bridgey from Sleeping and Deep sleeping apps. Auto-disable unused apps and Adaptive battery are not listed. |
| Xiaomi, Redmi, Poco (MIUI, HyperOS) | Not tried | Background work usually fails on default settings. Autostart must be on and Battery saver set to No restrictions; locking the app in Recents keeps it through Clear all. MIUI is reported to not rebind notification listeners after a kill. ([dontkillmyapp](https://dontkillmyapp.com/xiaomi), [ListenBrainz #772](https://github.com/metabrainz/listenbrainz-mobile/issues/772)) | Autostart, No restrictions, battery optimisation and lock in Recents. "Pause app activity if unused" is not listed. |
| Google Pixel | Not tried | Close to stock Android: Doze, Adaptive Battery and a Background restriction the user can set by accident. A rarely opened app is paused ("Pause app activity if unused") after months. ([dontkillmyapp](https://dontkillmyapp.com/google), [Android hibernation](https://developer.android.com/topic/performance/app-hibernation)) | App battery usage set to Unrestricted, Adaptive Battery, and Pause app activity if unused off, for Android 14 to 16. |
| Oppo and Realme (ColorOS), Vivo and iQOO | Not tried | Aggressive background limits; check battery, auto launch and notification access. | Have their own checklists. |
| Motorola, Nothing, Honor, Huawei | Not tried | Honor (MagicOS) is reported to not rebind notification listeners after an update. ([ListenBrainz #772](https://github.com/metabrainz/listenbrainz-mobile/issues/772)) | No checklist. |

### Pixel steps

The steps follow Google's own pages for Android 14 to 16. Nobody has reported running them on a Pixel yet.

1. **Settings > Apps > Bridgey by Round Robin > App battery usage:** tap **Allow background usage**, then choose **Unrestricted**
   ([Pixel Help](https://support.google.com/pixelphone/answer/7015477)).
2. **Unused app settings,** on the same app's page: turn off **Pause app activity if unused**. Some versions call it **Manage app if unused**
   ([Pixel Help](https://support.google.com/pixelphone/answer/13627979)).
3. **Settings > Battery > Battery Saver > Adaptive Battery** can stay on, because Unrestricted already keeps Bridgey out of it. Turn it off only
   if notifications still arrive late.

## macOS versions

**On this Mac** for codes needs macOS 13.3 or later. On 13.0 to 13.2 you can use the Cloud option instead, which has not been tried there.

After an update, macOS may ask again for Accessibility or show it as on without effect, because the app is not signed with an Apple
Developer ID. This has not been tested across versions. [What to do](troubleshooting.md#a-mac-permission-is-missing).

## How to report a result

Open an issue at [github.com/round-robin-solutions/bridgey/issues](https://github.com/round-robin-solutions/bridgey/issues). Reports of things that
work are as useful as reports of things that fail. Include:

1. **The devices:** the phone's make, model and Android version, and the computer's model or processor and system version.
2. **The Bridgey version on each,** and the update channel.
3. **What you tried and what happened.** For a success, name the features you checked.
4. For a failure, [diagnostics from each device](troubleshooting.md#report-a-problem).

Do not paste clipboard text, notification text, codes, phone numbers or file names into an issue.

See also: [user guide](user-guide.md), [troubleshooting](troubleshooting.md), [diagnostics](diagnostics.md).
