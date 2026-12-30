# Bridgey by Round Robin for Linux

The Linux app: pairing with phones, other computers and servers (protocol 2), a home screen with each device's status
and battery, the clipboard both ways, files both ways, the phone's notifications as desktop notifications with their
buttons and a reply, codes, links, find device both ways, the phone's media buttons for what plays here, and Connect
away from home. It keeps running in the background, with an icon in the tray where the desktop has one.

Files and folders go from a device card's **Send files** and **Send folder**, by dragging them onto the window or a card, from the tray menu, or from
the file manager: **Send to Bridgey** in Files (Nautilus) and Nemo (right-click, **Scripts**) and in Dolphin. Received
files go to Downloads/Bridgey (Settings > Sharing > Files changes it) and are never overwritten. A file that breaks off
goes on from where it stopped when the device is back within 24 hours, also after a restart, and so does a folder.

**Files** browses a phone that has Let other devices browse this phone on: its places and folders, photos and videos by
day, documents and what is newest, as a list or a grid. Downloads go to the receive folder or one you choose, files can be
added to the folder on screen where the phone allows changes, and a selection can be dragged to a file manager, which
downloads it only once that app asks for it. Thumbnails are asked for only for what is on screen and kept in memory up to
96 MB; the phone's WebP is decoded in the app (`image-webp`), because GTK reads it only with a loader many desktops lack.

**Messages** shows an Android phone's texts once Settings > Phone > Text messages is on here and on the phone: read,
reply, start a new one with the phone's contacts, choose the SIM, see and save pictures. rust/client keeps up to 200
conversations in owner-only files under the data folder (only with Keep conversations on this computer on), pictures
stay in memory, and drafts last until Bridgey quits. A text's desktop notification can be answered even when its
messaging app offers no Reply, and clicking it opens the conversation.

**Screen** on a phone's card shows the phone's screen in a window of its own, once Settings > Phone > Show phone screens
is on here and Share screen with other devices is on there. **Control** taps, scrolls and types on the phone. F9 starts
and stops it, so the keyboard is never caught in the picture; F11 is full screen. GStreamer decodes the video
(`src/platform/video.rs`) with the best H.264 decoder installed. The packages depend on GStreamer itself and recommend
the decoders: `gstreamer1.0-libav` and `gstreamer1.0-plugins-bad` on Debian and Ubuntu, and `openh264`,
`gstreamer1-plugin-openh264` and `gstreamer1-plugins-bad-free` on Fedora. Without one, the window says what to install.

**Calls** dials through the phone once Settings > Phone > Calls window is on here and this computer is allowed under Calls
window there: a keypad, the phone's contacts and recent calls, its SIMs and its WhatsApp. The phone places every call, so
the sound stays on it, and it refuses emergency numbers. A call that comes in shows as a desktop notification with the
phone's own buttons, and as a card over every page. The desktop entry offers Bridgey for `tel:` links without making it
the default; a link opens Calls with the number filled in and never dials by itself. With **Contacts** or **Call history** on
under Settings > Phone for a phone, rust/client keeps that copy in owner-only files, and Calls and new messages use it while
the phone is away.

**Settings** shared with your other devices stay the same on all of them (Settings > App > Sync settings with paired devices). A mark on a
row shows that a device differs; click it, or right-click the row, for each device's value, **Apply to all** and **Only on this
computer**. The shared ones are in `AppSettings::shared`.

**Account or Tailscale** (Settings > Devices) puts the person's own devices on one signed list: adding a device with the six
digits and All my devices or Only this computer, restoring this computer, the recovery key, Remove and Save a copy.
rust/client holds the list and makes and checks every signature. `src/account.rs` has the flows, `src/model/account.rs` what
the page shows, and `src/accounts.rs` the two services: sign-in and the locked box. The sign-in is kept in
`core/signin.json` in the data folder, for the owner only, like the pairing data. Before the list changes, polkit asks for the
person's own password (`data/in.roundrobin.bridgey.policy`, installed by the packages), so a source build or a desktop without a
polkit agent can show the list but not change it. While `ACCOUNTS_SIGN_IN_URL` and `ACCOUNTS_BOX_URL` in
`rr-edition.properties` are empty, Google and email are hidden and Tailscale works. A computer that is set up again gets its
muted apps and each device's switches back from the list, except for screens, calls, contacts and call history.

## What each desktop allows

| | GNOME on Wayland | KDE Plasma on Wayland | Sway, Hyprland, COSMIC, niri, labwc | Any desktop on X11 |
| --- | --- | --- | --- | --- |
| Clipboard, this computer to another device | in the background, through XWayland | in the background (data-control) | in the background (data-control) | in the background |
| Clipboard, another device to this computer | set at once, through XWayland | set at once | set at once | set at once |
| Tray icon | only with the AppIndicator extension (Ubuntu turns it on); otherwise none, and Bridgey opens from the app grid | yes | with a bar that shows StatusNotifierItems (waybar) | yes on Xfce, Cinnamon, MATE, Budgie |
| Notification buttons | up to three, Reply opens Bridgey | yes, and Reply in the banner | depends on the daemon (mako, dunst, swaync show them) | depends on the daemon |
| Start at sign-in | yes | yes | if the session runs XDG autostart | yes |
| Whether you're using this computer | yes (Mutter's idle monitor) | yes | not yet: reported as unknown | yes |

GNOME's compositor (Mutter) offers no clipboard protocol for apps in the background (checked here with Mutter 46;
upstream declined the request) and gives the Wayland clipboard only to the app in front. Bridgey therefore talks to the X11 clipboard of XWayland, which Mutter
keeps in step with the Wayland clipboard both ways (spice-vdagent works the same way). If a GNOME session runs without
X11 support at all, Bridgey falls back to the window in front: it reads copies made elsewhere when you bring Bridgey
forward, **Send copied item** in the tray or the menu brings it forward for a moment, and text from another device
waits on a banner with **Copy**. Settings > Sharing > Clipboard says which of these applies.

Automatic clipboard sends copied text only. Copied images and files go to the other device as files when you choose
**Send copied item**.
Its own images and files reach this computer the same way, as files; the clipboard offer protocol
(`clipboard_files_draft1`) is not in rust/client yet.

Text a password manager marks secret (`x-kde-passwordManagerHint`, which KeePassXC sets) is never sent by itself.

## How it is built

- **UI:** GTK 4 and libadwaita through gtk-rs, in the edition's "Stream" style: the Midnight Aurora palette of the Mac
  and Windows apps as libadwaita's colours, Space Grotesk headings and the aurora ring on connected devices. It follows
  the desktop's light or dark style unless Settings > App > Appearance says otherwise, and keeps motion to opacity;
  the desktop's reduce animation setting and Settings > App > Reduce motion both turn it off.
- **App code:** Rust, linked to [`rust/client`](../rust/client) as a crate (no C ABI). The model (`src/state.rs`) takes
  the client's events and returns what the desktop should do, so it is tested without GTK.
- **Desktop:** D-Bus through zbus (notifications, MPRIS media players, the screen lock and idle time, the file manager),
  StatusNotifierItem through ksni, the clipboard through Wayland's data-control protocols (wayland-client) or X11
  (x11rb), XDG autostart and desktop entries.
- **Pairing data** is in `~/.local/share/in.roundrobin.bridgey` (folder 0700, files 0600), as the agent CLI keeps
  it. The Secret Service is a later step.
- **Packaging:** a .deb and an .rpm per architecture (x86_64, aarch64), built on Ubuntu 24.04 against the
  distribution's own GTK 4 (4.14 or later) and libadwaita (1.5 or later): Ubuntu 24.04, Debian 13, Fedora 40 and newer.
  Bridgey updates itself from the package the feed names for its format, installed with the system's package tool
  through pkexec. A Flatpak would need the portals for the clipboard and the tray, which do not cover what Bridgey does
  in the background yet.

gtk-rs directly rather than Relm4: the app is a handful of pages drawn from one state, which a small model and plain
widgets express well; Relm4 adds a macro layer and follows gtk-rs releases with a delay.

| Folder | What it is |
| --- | --- |
| `src/state.rs` | The state and the event handling, without GTK. |
| `src/ui` | The window, Home, Notifications, pairing, Settings and a page per phone feature. |
| `src/platform` | Notifications, the tray, the clipboard (data-control, X11), battery, sound, media, activity, autostart, the app menu entry and file manager actions. |
| `src/update.rs` | Self-update from the .deb or .rpm. |
| `tests/ui_smoke.py` | The UI smoke test: the real app under a headless display, paired with the scripted peer. |
| `packaging/packages.sh` | The .deb and .rpm. |
| `build/Dockerfile` | Ubuntu 24.04 with the packages the build and the tests need. |

## Build and test

```sh
scripts/rr/build-linux.sh               # on Ubuntu 24.04 or later with linux/build/packages.txt installed
scripts/rr/build-linux.sh --container   # anywhere with Docker
```

It runs rust/client's tests, the app's clippy and unit tests, the UI smoke test under Xvfb (English and Russian, light
and dark, then self-update from a local feed) and under headless sway (Wayland, the data-control clipboard), builds the
.deb and .rpm and starts the packaged app. Output in `linux/out`: `Bridgey-RR-<version>-linux-<arch>.deb` and `.rpm`,
`SHA256SUMS`, `screenshots/` and `logs/`.

CI runs it as the `linux` task on GitHub's hosted `ubuntu-24.04` runners (task definitions:
[`ci/rr-ci-linux-task.json`](../ci/rr-ci-linux-task.json)). The UI smoke test also runs under a headless GNOME
compositor (`tests/headless-mutter.sh`, with `mutter` and `xwayland` installed).

## Installing a test build

Install the package for your system, by opening it in your software centre or from a terminal:

```sh
sudo apt install ./Bridgey-RR-<version>-linux-x86_64.deb     # Ubuntu, Debian, Mint, Pop!_OS
sudo dnf install ./Bridgey-RR-<version>-linux-x86_64.rpm     # Fedora (zypper install on openSUSE)
```

Then open Bridgey from the app menu. It starts at sign-in. A firewall must let other devices reach TCP port 42458 on
the local network.

Bridgey updates itself from the edition's Stable, Beta and Nightly feeds: it offers a new version on Home or in
Settings > App > Updates, checks the download's size, checksum and the release key's signature, and installs the
new package when you say Install, after your password.

A second copy doesn't start another app; it brings the running one forward. It also takes `--background`, `--pair`,
`--settings`, `--send-dialog`, `--send <files or folders>` (what Send to Bridgey runs), `--quit` and a `tel:` address.

Test hooks: `BRIDGEY_DATA_DIR` runs a separate profile, with its own pairing data, its own single instance, and never
the autostart entry, the app menu or the file manager actions. `BRIDGEY_PORT` and `BRIDGEY_DISCOVERY=0` change the port
and turn off discovery; `BRIDGEY_CONNECT=0` keeps Connect away from home off. `BRIDGEY_NO_BROWSER=1` logs links instead
of opening them. `BRIDGEY_RECEIVE_DIR` moves the default receive folder. `BRIDGEY_LANG` (en, ru) picks the language.
`BRIDGEY_BATTERY=<level>,<0|1>` stands in for a battery. `BRIDGEY_DATA_CONTROL=0` and `BRIDGEY_X11_CLIPBOARD=0` turn
off the background clipboard routes. `BRIDGEY_UPDATE_FEED_BASE`, `BRIDGEY_UPDATE_TRUSTED_PREFIX`,
`BRIDGEY_UPDATE_PUBLIC_KEY` and `BRIDGEY_UPDATE_CURRENT_BUILD` point a separate profile's updater at a test feed, and
`BRIDGEY_PACKAGE_FORMAT` (deb, rpm) and `BRIDGEY_UPDATE_INSTALLER` (called with the package in place of pkexec) stand
in for an installed package. `BRIDGEY_ACCOUNTS_SIGN_IN_URL` and `BRIDGEY_ACCOUNTS_BOX_URL` name test services for accounts,
over https (a normal install ignores them all). `BRIDGEY_TEST_CONTROL=<socket>` (a separate profile only) opens the control socket the
smoke test drives.

## Not yet

- Continuing a folder or a Files download that broke off (rust/client starts it again).
- This computer's screen on the phone.
- The clipboard offer protocol (images and files on the clipboard itself, rather than as files).
- Pairing data in the Secret Service (GNOME Keyring, KWallet).
- The Bluetooth companion link Android asks for before it shares the text of code messages (Windows advertises it;
  Linux would through BlueZ). Until then Bridgey answers that it is unsupported, and codes show only where the phone
  shares the text anyway.
- A Flatpak, and the portals it would need (the clipboard, a global shortcut for Send copied item).
- Browser extensions (the native messaging host).
- Package signatures beyond the update signature, or an apt/dnf repository.
