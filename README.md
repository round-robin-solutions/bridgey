# Bridgey by Round Robin

Bridgey connects your Android phone, Macs, Windows PCs, Linux computers and servers. Copy on one and paste on another,
answer the phone's notifications, calls and texts from your computer, and move files between them. It is free, open
source and needs no account. An [optional one](docs/user-guide.md#account) gets your devices back on a new phone.

<table>
<tr>
<td align="center" width="40%">
<picture>
<source media="(prefers-color-scheme: dark)" srcset="docs/images/mac-code-card-dark.png">
<img src="docs/images/mac-code-card-light.png" width="300" alt="A card on the Mac with a sign-in code that arrived on the phone, and a Copy code button.">
</picture>
</td>
<td align="center" width="35%">
<picture>
<source media="(prefers-color-scheme: dark)" srcset="docs/images/mac-drop-to-send-dark.png">
<img src="docs/images/mac-drop-to-send-light.png" width="260" alt="Drop to send on the Mac: a tile for a phone, a tile for a tablet and a tile for the tray.">
</picture>
</td>
<td align="center" width="25%">
<picture>
<source media="(prefers-color-scheme: dark)" srcset="docs/images/android-touchpad-dark.png">
<img src="docs/images/android-touchpad-light.png" width="170" alt="The phone as a touchpad for a Mac, with tabs for Touchpad and Slides and a Stop button.">
</picture>
</td>
</tr>
<tr>
<td align="center">Copy a sign-in code from the phone</td>
<td align="center">Drop files to send them</td>
<td align="center">Control a Mac from the phone</td>
</tr>
</table>

## What it does

- **Clipboard:** copy text on one device and paste it on another. Images and files work between the phone and Macs.
- **Notifications:** see the phone's notifications on the computer you are using, and reply where the app allows it.
- **Calls and texts:** answer or decline calls, dial, and read and reply to text messages. Sign-in codes get a Copy code
  button.
- **Files:** send files and folders, and browse the phone's photos and folders from a Mac or PC. A transfer that breaks
  off can carry on where it stopped.
- **Links:** send a page from Chrome, Edge, Firefox, Brave or Arc with the
  [browser extension](docs/browser-extensions.md).
- **Screen and control:** see the phone's screen on a Mac or PC, see a Mac's screen on the phone, and use the phone as
  a touchpad, keyboard or slide clicker for a Mac.
- **Away from home:** your devices stay connected on different networks, with no VPN on the phone.
- **Servers and scripts:** the `bridgey` command [moves files between your own machines](docs/cli-machines.md) and
  [lets a server reach your phone](docs/agent-cli-setup.md).

The [user guide](docs/user-guide.md) covers each one.

## Install

Install Bridgey on two or more devices, then [pair them](docs/user-guide.md#pair-two-devices). The files are on the
[releases page](https://github.com/round-robin-solutions/bridgey/releases/latest). Full steps, checksums and removal are
in the [install guide](docs/install.md).

| Device | Needs | Install |
| --- | --- | --- |
| Android | Android 8 or later, 64-bit | Download the `.apk` and open it, or use Obtainium (below) |
| Mac | macOS 13 or later, Apple silicon | `brew install --cask round-robin-solutions/tap/bridgey-rr`, or the `.dmg` |
| Windows | Windows 10 version 2004 or later, x64 or Arm64 | Run the `-setup.exe` for your processor |
| Linux | Ubuntu 24.04, Debian 13, Fedora 40 or newer, x86_64 or aarch64 | Install the `.deb` or `.rpm` |
| `bridgey` command | macOS or Linux | See [install the command](docs/cli-machines.md#install) |

macOS and Windows warn you the first time, because the apps do not yet have a certificate that Apple or Microsoft
trusts. The Homebrew command avoids the Mac warning. The install guide shows how to get past both.

To install and update on Android with [Obtainium](https://obtainium.imranr.dev), open one of these on the phone:

<!-- obtainium:start markdown -->
[Stable](https://apps.obtainium.imranr.dev/redirect?r=obtainium%3A%2F%2Fapp%2F%257B%2522id%2522%253A%2522in.roundrobin.bridgey%2522%252C%2522url%2522%253A%2522https%253A%252F%252Fgithub.com%252Fround-robin-solutions%252Fbridgey%2522%252C%2522author%2522%253A%2522Round%2520Robin%2522%252C%2522name%2522%253A%2522Bridgey%2520by%2520Round%2520Robin%2522%252C%2522additionalSettings%2522%253A%2522%257B%255C%2522includePrereleases%255C%2522%253Afalse%257D%2522%257D) | [Beta](https://apps.obtainium.imranr.dev/redirect?r=obtainium%3A%2F%2Fapp%2F%257B%2522id%2522%253A%2522in.roundrobin.bridgey%2522%252C%2522url%2522%253A%2522https%253A%252F%252Fgithub.com%252Fround-robin-solutions%252Fbridgey%2522%252C%2522author%2522%253A%2522Round%2520Robin%2522%252C%2522name%2522%253A%2522Bridgey%2520by%2520Round%2520Robin%2522%252C%2522additionalSettings%2522%253A%2522%257B%255C%2522includePrereleases%255C%2522%253Atrue%252C%255C%2522filterReleaseTitlesByRegEx%255C%2522%253A%255C%2522%255B0-9%255D%252B%255B.%255D%255B0-9%255D%252B%255B.%255D%255B0-9%255D%252B%28-rr%255B.%255D%255B0-9%255D%252B%29%253F%28-beta%255B.%255D%255B0-9%255D%252B%29%253F%2524%255C%2522%257D%2522%257D)
<!-- obtainium:end -->

The apps update themselves. Changes are in the [changelog](CHANGELOG.md).

## Limits

- **iPhone and iPad:** the app is not published yet. There is nothing to install.
- **Copying from the phone:** a copy on the phone reaches your computer by itself only while Bridgey is open. Otherwise
  tap **Send copied item** in the notification or Quick Settings. Since Android 10 an ordinary app
  [cannot read the clipboard in the background](https://developer.android.com/about/versions/10/privacy/changes#clipboard-data).
- **Copying from a computer:** one click or shortcut sends it. Turn on **Automatic clipboard** to send every copy by
  itself.
- **Phones:** some makers stop apps in the background. The [compatibility list](docs/compatibility.md) shows what has
  been tested and which settings to change.

## Privacy

- You need no account, and there is no advertising and no analytics. What you send is encrypted between your devices.
- With the optional account we hold your email, sign-in times and IP addresses, and a locked copy of your device list and settings that we
  cannot open. [Continue with Tailscale](docs/user-guide.md#account) instead stores nothing with us.
- Away from home, Bridgey uses Round Robin's connect service and, when your devices cannot reach each other directly, a
  relay run by Cloudflare or Round Robin. They see public IP addresses, timing and size, never your content. This is on
  by default: turn it off in **Settings > Devices > Connect away from home** (**Settings > Away from home** on Windows).
- Finding codes is off until you turn it on. When you turn it on on the phone, texts that look like they have a code and that
  the phone cannot read itself go through Round Robin's relay to Cloudflare, without the sender. One switch turns that off. On
  the Mac, a model on the Mac reads them unless you choose the cloud, which gets the message text and sender.
- There has been no independent security audit. [SECURITY.md](SECURITY.md) has the details and the open issues, and the
  [privacy policy](https://roundrobin.in/bridgey/privacy) covers the Android app.

## Help

Start with [troubleshooting](docs/troubleshooting.md). If that does not solve it,
[open an issue](https://github.com/round-robin-solutions/bridgey/issues/new/choose). Report a security problem
[privately](SECURITY.md#reporting-a-vulnerability).

All guides and developer documents are in the [documentation index](docs/README.md). To build Bridgey or send a change,
read [CONTRIBUTING.md](CONTRIBUTING.md).

## Credit and licence

Bridgey by Round Robin is built on [Bridgey](https://github.com/singeol/bridgey) by Semyon Mikhailov. It is a separate
app with its own releases and installs next to the original.

[MIT licence](LICENSE). Third-party licences are in [licences](licences) and [NOTICE](NOTICE).
