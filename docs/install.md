# Install Bridgey

Install Bridgey on two or more of your devices, then [pair them](user-guide.md#pair-two-devices). It is free and
needs no account.

| Device | What you need | File |
| --- | --- | --- |
| Android phone or tablet | Android 8.0 or later, 64-bit | name ends in `-Android.apk` |
| Mac | macOS 13 or later, Apple silicon | name ends in `-macOS.dmg` |
| Windows PC | Windows 10 version 2004 or later, or Windows 11 | `-windows-x64-setup.exe`, or `-windows-arm64-setup.exe` for an Arm PC |
| Linux computer | Ubuntu 24.04, Debian 13, Fedora 40 or anything newer | `-linux-x86_64` or `-linux-aarch64`, as `.deb` or `.rpm` |
| Server or terminal | Linux or macOS | the [`bridgey` command](#the-bridgey-command) |

The apps are on the [latest release](https://github.com/round-robin-solutions/bridgey/releases/latest) page, under
Assets. There is no iPhone or iPad app to install yet. The Mac app does not run on Intel Macs; the `bridgey` command does.

Contents: [Android](#android), [Mac](#mac), [Windows](#windows), [Linux](#linux), [the bridgey command](#the-bridgey-command),
[browser extensions](#browser-extensions), [check a download](#check-a-download), [updates](#updates),
[uninstall](#uninstall).

## Android

1. On the phone, open the [latest release](https://github.com/round-robin-solutions/bridgey/releases/latest) and download
   the file ending in `-Android.apk`.
2. Open the file. Android asks you to allow installs from your browser or file manager. Allow it, then tap **Install**.
3. Open **Bridgey** and follow the welcome screen. In Android's settings the app is listed as **Bridgey by Round Robin**.

If Android will not let you turn on notification access, see
[Android blocks a permission](troubleshooting.md#android-blocks-a-permission).

### Android with Obtainium

[Obtainium](https://obtainium.imranr.dev) installs and updates apps straight from GitHub releases. With it installed,
open one of these links on the phone. Android still asks before each install.

<!-- obtainium:start markdown -->
[Stable](https://apps.obtainium.imranr.dev/redirect?r=obtainium%3A%2F%2Fapp%2F%257B%2522id%2522%253A%2522in.roundrobin.bridgey%2522%252C%2522url%2522%253A%2522https%253A%252F%252Fgithub.com%252Fround-robin-solutions%252Fbridgey%2522%252C%2522author%2522%253A%2522Round%2520Robin%2522%252C%2522name%2522%253A%2522Bridgey%2520by%2520Round%2520Robin%2522%252C%2522additionalSettings%2522%253A%2522%257B%255C%2522includePrereleases%255C%2522%253Afalse%257D%2522%257D) | [Beta](https://apps.obtainium.imranr.dev/redirect?r=obtainium%3A%2F%2Fapp%2F%257B%2522id%2522%253A%2522in.roundrobin.bridgey%2522%252C%2522url%2522%253A%2522https%253A%252F%252Fgithub.com%252Fround-robin-solutions%252Fbridgey%2522%252C%2522author%2522%253A%2522Round%2520Robin%2522%252C%2522name%2522%253A%2522Bridgey%2520by%2520Round%2520Robin%2522%252C%2522additionalSettings%2522%253A%2522%257B%255C%2522includePrereleases%255C%2522%253Atrue%252C%255C%2522filterReleaseTitlesByRegEx%255C%2522%253A%255C%2522%255B0-9%255D%252B%255B.%255D%255B0-9%255D%252B%255B.%255D%255B0-9%255D%252B%28-rr%255B.%255D%255B0-9%255D%252B%29%253F%28-beta%255B.%255D%255B0-9%255D%252B%29%253F%2524%255C%2522%257D%2522%257D)
<!-- obtainium:end -->

Stable gives you tested releases. Beta gives you both Beta and Stable releases.

## Mac

### With Homebrew

```sh
brew install --cask round-robin-solutions/tap/bridgey-rr
```

This installs the newest Stable release from
[our tap](https://github.com/round-robin-solutions/homebrew-tap). Homebrew may ask you to trust the tap first.

The cask also removes the quarantine flag that macOS puts on downloads, so you skip the warning described below. Bridgey
is not signed with an Apple Developer ID or notarised, so if you prefer to see that warning and decide yourself, use the
DMG.

### With the DMG

1. Download the file ending in `-macOS.dmg` from the
   [latest release](https://github.com/round-robin-solutions/bridgey/releases/latest) and open it.
2. Drag **Bridgey by Round Robin** to Applications.
3. Open it. macOS blocks it the first time, because Apple has not checked the app.

   On **macOS 15 and later**: close the warning, open **System Settings > Privacy & Security**, scroll down to Security
   and click **Open Anyway** next to Bridgey. Confirm with your password. The button is there for about an hour after you
   tried to open the app. Right-clicking the app and choosing Open does not work on these versions.

   On **macOS 13 and 14**: close the warning, right-click the app in Applications, choose **Open**, then **Open** again.
4. If macOS asks about devices on your local network, choose **Allow**. Bridgey cannot find your other devices without it.

Bridgey sits in the menu bar and has no Dock icon. [Check the download](#check-a-download) before step 3 if you want to be
sure the file is ours.

Bridgey by Round Robin installs next to the original Bridgey. Both use the same port, so quit one before you open the
other.

## Windows

1. Download the setup file from the
   [latest release](https://github.com/round-robin-solutions/bridgey/releases/latest). Most PCs need the one ending in
   `-windows-x64-setup.exe`. For a PC with an Arm processor, such as a Snapdragon, take `-windows-arm64-setup.exe`. Your
   type is in **Settings > System > About**, next to **System type**.
2. Open it. The setup file is not signed, so Windows shows "Windows protected your PC". Choose **More info**, then **Run
   anyway**. Your browser may also ask you to keep the file.
3. Follow the steps. It installs for your user only and needs no administrator password.
4. When Windows Firewall asks, allow Bridgey on private networks. Without this your other devices cannot connect. Bridgey
   listens on TCP port 42458.

Bridgey opens when setup ends and stays in the notification area by the clock.

## Linux

The packages use your system's own GTK 4 (4.14 or later), libadwaita (1.5 or later) and glibc (2.39 or later). Ubuntu
22.04 and Debian 12 are too old. Builds are tested on Ubuntu 24.04 only; see
[compatibility](compatibility.md#windows-and-linux).

1. Download the package from the
   [latest release](https://github.com/round-robin-solutions/bridgey/releases/latest). Take `x86_64` for Intel and AMD
   processors and `aarch64` for Arm. `uname -m` prints which one you have.
2. Install it from the folder you saved it in:

   ```sh
   sudo apt install ./Bridgey-RR-*-linux-x86_64.deb      # Ubuntu, Debian and systems based on them
   sudo dnf install ./Bridgey-RR-*-linux-x86_64.rpm      # Fedora
   ```

   On Arm, write `aarch64` in place of `x86_64`. Keep only one version in the folder, or give the full file name. The
   packages carry no GPG signature, so your package tool may say so. You can [check the download](#check-a-download)
   instead.
3. Open **Bridgey by Round Robin** from your apps.
4. If you use a firewall, let devices on your network reach TCP port 42458. With ufw:

   ```sh
   sudo ufw allow 42458/tcp
   ```

On GNOME the tray icon needs the AppIndicator extension, which Ubuntu turns on for you. Without it Bridgey still runs, and
you open it from your apps.

If you have the AppImage from version 1.0, install the package by hand once. After that Bridgey updates itself.

## The bridgey command

`bridgey` is a separate program for terminals, servers and scripts. It
[moves files between your own machines](cli-machines.md) and lets a [server reach your phone](agent-cli-setup.md). It
runs on Linux (x86_64 and aarch64) and on macOS (Apple silicon and Intel), not on Windows. You do not need it to use the
apps.

```sh
curl -fsSL https://github.com/round-robin-solutions/bridgey/releases/download/cli-v0.4.2/install.sh | sh
```

The script picks the build for your machine, checks it against the release's `SHA256SUMS` and puts `bridgey` in
`~/.local/bin`. It does not use root. If your shell cannot find `bridgey` afterwards, add that folder to your `PATH`; the
script prints the line for it.

The command has its own version numbers, in releases tagged `cli-v`.
[This list](https://github.com/round-robin-solutions/bridgey/releases?q=cli-v&expanded=true) shows the newest one. To
update, run the installer of the newest release, then `bridgey service install` to restart the service.

## Browser extensions

The extension sends the page you are on, or a link, to one of your devices. It works with Bridgey on a Mac or a Windows
PC. It is not in the browsers' stores yet, so you add it by hand:

1. Turn it on in Bridgey. On a Mac, open **Settings > Sharing > Links**, find **Browser extensions** and choose
   **Install**. On Windows, open **Settings > Media and actions** and turn on **Browser extensions**.
2. Download the zip for your browser from the
   [latest release](https://github.com/round-robin-solutions/bridgey/releases/latest):
   - **Chrome, Brave, Arc:** unzip `-Chrome.zip` into a folder you will keep. Open `chrome://extensions`, turn on
     **Developer mode**, choose **Load unpacked** and pick that folder.
   - **Edge:** do the same with `-Edge.zip` at `edge://extensions`.
   - **Firefox:** open `about:debugging#/runtime/this-firefox`, choose **Load Temporary Add-on** and pick `-Firefox.zip`.
     Firefox removes it when it quits, so you have to add it again each time.
3. Pin the Bridgey button to the toolbar.

An extension you added by hand does not update itself. To update it, unzip the new release over the same folder and
reload the extension on the browser's extensions page.

## Check a download

Every release has a file called `SHA256SUMS` with the checksum of each download. Save it to the same folder as the
download, open a terminal there and run the line for your system.

On a Mac:

```sh
grep -e '-macOS.dmg$' SHA256SUMS | shasum -a 256 -c -
```

On Linux:

```sh
sha256sum -c --ignore-missing SHA256SUMS
```

Both print the file name and `OK`. On Windows, in PowerShell:

```powershell
Get-FileHash .\Bridgey-RR-*-setup.exe
Select-String -Path SHA256SUMS -Pattern setup.exe
```

The long number must be the same in both answers; capital letters do not matter. For the Android app, check the APK on a
computer in the same way before you copy it to the phone.

A match shows that the file is the one on the release page. It does not protect you if someone could change the release
page itself.

## Updates

The apps look for updates themselves. The settings are in **Settings > App > Updates** on the phone, the Mac and Linux,
and in **Settings > Updates** on Windows.

Stable is the default channel. Beta gets new features earlier, and Nightly is built from every change. The guide has
[the channels in full](user-guide.md#update-channels-and-updates), and [Update all](user-guide.md#update-all), which
updates your phone and Macs together.

You can also install a newer version over the old one by hand. Your pairings and settings stay.

## Uninstall

First **Forget** the device on each of your other devices, so that none of them still trusts it. Files you received stay
where they are.

**Android.** Uninstall **Bridgey by Round Robin** in Android's app settings. If you linked the phone for codes, also remove
the link in Android's settings for connected devices.

**Mac.** With Homebrew, this removes the app and its data:

```sh
brew uninstall --cask --zap bridgey-rr
```

Otherwise quit Bridgey and move **Bridgey by Round Robin** from Applications to the Bin. To remove its data too, delete
`~/Library/Application Support/in.roundrobin.bridgey` and `~/Library/Caches/in.roundrobin.bridgey`.

**Windows.** Open **Settings > Apps** and uninstall **Bridgey by Round Robin**. Your pairings and settings
stay in `%LOCALAPPDATA%\Bridgey by Round Robin`; delete that folder if you want them gone.

**Linux.** In Bridgey's Settings, turn off **App > Start at sign-in** and **Sharing > Send to Bridgey in Files**, so nothing
is left that points at the app. Quit Bridgey, then:

```sh
sudo apt remove bridgey-rr      # or: sudo dnf remove bridgey-rr
```

To remove its data too, delete `~/.local/share/in.roundrobin.bridgey` and `~/.cache/in.roundrobin.bridgey`.

**The `bridgey` command.**

```sh
bridgey service uninstall
rm -rf ~/.config/bridgey ~/.local/bin/bridgey
```

**Browser extension.** Remove it on the browser's extensions page. On a Mac, also choose **Remove** beside **Browser
extensions** in Bridgey.
