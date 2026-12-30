# Security

Bridgey has had no independent security audit. The project's own reviews are the
[1.0 review](docs/security-review-1.0.md) and the [0.10 review](docs/security-review-0.10.md).

## Reporting a vulnerability

[Report it privately on GitHub](https://github.com/round-robin-solutions/bridgey/security/advisories/new). Do not open a
public issue.

Include the version or commit, the platform, the steps to reproduce it and what an attacker gains. Use made-up data: leave
out real clipboard text, messages, notifications and codes.

## Supported versions

Security fixes go into the next release. Older releases do not get separate fixes, so keep Bridgey up to date.

## Known limits

- **Update feeds on Mac and Windows are not signed yet.** Each app download is signed and checked before it is installed.
  The feed that names the download is protected only by HTTPS. Someone who could change the release files, but did not
  have the signing key, could offer an older signed build as if it were new. The Linux app uses the same feed and the same
  checks as Windows. Android is not affected, because it also checks the version and signer inside the APK.
- **The Mac app is not notarised by Apple, and the Windows installer has no Microsoft-trusted certificate.** Both systems
  warn you on first launch.
- **Pairs made on version 0.9 or older can be held on the older protocol** by an attacker who is on the network path every
  time the two devices connect. One session on protocol 2 ends this for good. Pairing again also fixes it.
- **There is no key rotation.** If a device's key may have been copied, forget that device everywhere and pair again.

Other open findings are listed in the [1.0 review](docs/security-review-1.0.md#open).

## Threat model

Bridgey assumes the network is hostile. An attacker may announce fake devices, read and change traffic, replay it, race
connections or flood a device. The connect service and relays are open to anyone on the internet, and whoever runs them
may be curious. A device you paired may later be compromised. Other apps and other users on the same computer are not
trusted.

Bridgey trusts the operating system and its key store. It does not protect against a fully compromised operating system,
or against someone who blocks the network.

It aims for:

- both devices proving who they are on every connection
- content that nobody else on the path can read or change
- a first pairing that a person confirms on both devices
- actions that cannot be replayed
- only the access you gave each device, all of it removed when you forget the device

## Pairing and encryption

- **Pairing** uses ephemeral P-256 ECDH and HKDF-SHA-256, with a six-digit code on both screens. The first device commits
  to its key before the other answers, so a man in the middle cannot force the codes to match. The code protects you only
  if you compare the two screens. There is no automatic confirmation.
- **Reconnecting** checks the identity key stored at pairing. Names and addresses found on the network are never trusted.
- **On the local network** the apps use TCP. Feature content is encrypted with AES-GCM. There is no TLS on the local
  network, so routing headers and some acknowledgements and heartbeats can be read there. With protocol 2 every message
  after pairing carries an HMAC over its headers and sender, so they cannot be changed, replayed or reflected.
- **Pairing by invite** connects two of your own devices that are in different places. The link holds a random secret, works
  once and ends after 10 minutes or when you cancel it. Both devices still show a six-digit code to compare. Both sign every
  byte of the link and which kind of device each one is, so a changed link cannot pair. A device paired this way starts with
  everything off and always shows that it was paired by link. **Someone who gets hold of the link** can try to pair in your
  place, or use the invite up. They cannot read anything, and they get in only if you confirm a code that your own second
  device is not showing. Automatic clipboard never sends the link on. Send it only to yourself.
- **Away from home** the same session runs inside QUIC with TLS 1.3, and both identity keys sign that channel.
- **Old versions:** a first pairing with a protocol 1 device (Bridgey by Round Robin 0.9 and older, and the original
  Bridgey) is refused. Pairs made earlier still reconnect.
- **Files** are checked against their SHA-256 before they count as received.

The wire format is in [docs/protocol.md](docs/protocol.md).

## Forgetting a device

Forgetting a device deletes its key and permissions and closes the connection. It has to pair again to come back. Forget
it on both devices, since each one keeps its own record. Until you do, a compromised device can use everything you
allowed it.

## Your own devices

An account and Continue with Tailscale are both off until you turn one on. With either, your devices keep a signed list of each
other, so a yes on one adds a device for all and removing it once removes it everywhere.

- **Your devices decide.** Every change is signed by a device on the list or by your recovery key, and every device checks
  every signature. Our server, Tailscale, someone with your password, a guest, a server or an agent cannot add a device.
- **Adding needs a person.** You compare six digits on both screens and unlock the device you approve on. **Only this device** keeps the new one off the list.
- **With Tailscale** a computer also asks its own Tailscale whether the new device is yours. Shared and tagged machines
  are refused. Being on your tailnet is never enough.
- **A device added through the list** cannot see or control a screen, or run Mac actions, until you turn that on at each device. The list
  never replaces a key that you confirmed with a code. Servers, guests and agents are never on it.
- **The recovery key** can start the list again without any of your devices. The app shows it once, never sends it anywhere and does not keep it.
- **Our server can** hide a recent change, show an old box or delete it. Devices never go back to an older list, compare lists when they
  connect, and keep working without the box.
- **A removed device** gets no new box key. What it signed that the remover had not seen stops counting, whatever date it claims. It cannot be
  made to forget what it already received, and **a device that is offline trusts it until it hears of the removal.**

What can still go wrong:

- **Someone with your unlocked phone and its PIN** is you, as far as the list can tell. They can add a device or remove yours. Remove the
  phone from another device as soon as you can: that cancels what it did that this device had not seen, and any new recovery key it
  made in the last 7 days. Look through the device list for one you do not know. If they removed your devices first, use your recovery key, or start again.
- **Someone with your recovery key and your sign-in** can add a device. All your devices show it. Make a new key and type the old one
  to end it at once. Without the old one it keeps working for 7 days after another device shows the notice.
- **A program that can read your files** on a computer can read the list and the box key, as it can the device's own key.
- **Restoring with only the recovery key** cannot tell an old box from the latest one. The app shows the devices and the date first.
- **If Tailscale or your tailnet's administrator** says a stranger's device is yours, only the six digits stand in the way.

## Where keys are kept

Android keeps the identity key in Android Keystore. Windows encrypts it for your user account. Linux and the `bridgey`
command keep it in files that only your user can read.

With an account or Continue with Tailscale, the list, its box key and the sign-in are kept the same way on each device. On Android they are files
encrypted with a key in the Keystore, left out of every backup. Your password is never kept.

The Mac app keeps its key and its list of trusted devices in
`~/Library/Application Support/in.roundrobin.bridgey/trust-v3.json`. Only your user can read the file, and Time Machine
leaves it out. It is not in the Keychain, because without an Apple-issued certificate every update would make macOS ask
for your login password. Any program running as you can read this file and could pose as your Mac, as with SSH keys in
`~/.ssh`. FileVault protects it when the Mac is off. If it may have been copied, forget the Mac on each device and pair
again. More in [docs/rr-mac-signing.md](docs/rr-mac-signing.md).

### Email accounts watched for codes

A Mac can watch a mailbox for one-time codes. It is off until you add an account.

- **An app password opens the whole mailbox**, for reading, sending and deleting. Bridgey opens the inbox read-only and marks
  nothing as read. It looks only at mail that arrives while it watches, at most the first 64 KiB of each, and keeps none of it.
- **Connections** always use TLS and always check the certificate. No setting turns that off.
- **Passwords** are in `mail-accounts-v1.json`, next to the file above, with the same protection and not in the Keychain for the
  same reason. Each one is also encrypted with a key held by the Mac's Secure Enclave, so a copy of the file does not work on
  another computer. A program running as you on this Mac can still get at them. A Mac without a Secure Enclave keeps them
  unencrypted in that file and says so before you add an account. If a Mac that has one cannot make the key, nothing is saved.
- **Mail stays on the Mac.** It never goes to a Round Robin server, the cloud reader, a phone or an agent device. If you turned on
  **Let local agents read codes**, programs on this Mac can read the codes, except from the senders blocked there.

## What leaves your devices

There is no telemetry, advertising identifier or analytics. You never need an account.

- **Connect away from home** is on by default. It keeps a connection to `connect.roundrobin.in` and uses a relay, run by
  Cloudflare or Round Robin, only when your devices cannot reach each other directly. The service sees a random key and
  public address for each device, the app's version and platform, and which of those keys belong to a pair while they are
  online. A relay sees both public addresses. Both see timing and size. Neither sees device names, identity keys, file
  names or content. Turn it off in Settings and it stays off. Details:
  [what each party sees](docs/connect-anywhere.md#54-what-each-party-sees).
- **An account**, only if you make one. Our server keeps your email address, sign-in records and one locked box of at most 64 KB. It
  sees when you sign in and from which address, how many devices you have, and the box's size and when it changes. It cannot see
  device names, settings, keys or anything you send. A new device's request carries a one-time link and names nobody. More under
  [Your own devices](#your-own-devices).
- **Continue with Tailscale** sends us nothing.
- **Cloud reading of codes** sends text messages through Round Robin's relay to Cloudflare Workers AI to find the code. Finding
  codes is off until you turn it on.
  - **On the phone** the cloud comes on together with codes, with its own switch beside it. It gets only texts that look like
    they have a code and that the phone could not read, while no Mac or server of yours reads codes for it: at most 600
    characters, without the sender, links, phone numbers and other long numbers, also when written in groups. Installs that
    had codes on with the cloud off keep it off.
  - **On the Mac** it is off unless you choose it. It gets the sender and at most 600 characters of the message, without
    links and long numbers in the same way.
  - The relay keeps no logs and stores nothing. Email previews never go there: they go to your own paired devices, inside the
    encrypted session. The phone's optional code model is one download from GitHub and sends nothing.
- **Email accounts**, if you add any on a Mac, connect straight to your email provider.
- **Update checks and downloads** go to GitHub, which sees your address.

Logs and diagnostics leave out clipboard text, messages, notifications, codes and keys.

## What a paired device can do

- **Features** have a switch for everything and one for each device. On the phone and the Mac most are off until you turn
  them on. On Windows and Linux the clipboard, files, links and phone notifications start on.
- **Calls:** a paired computer can start a call without a tap on the phone only after you turn on Calls and allow
  Android's Phone permission. Numbers are checked, requests are rate limited, and emergency numbers are never dialled
  directly.
- **Contacts and call history:** a computer keeps a copy only after you turn that switch on for it on the phone and for the
  phone on the computer. Both are off by default, and servers and other phones never get them. The copy goes one way: a
  computer cannot change your contacts or history. It is kept in files only your user can read, encrypted for your account
  on Windows, left out of Time Machine on a Mac, and deleted when either switch goes off or you forget the phone. Deletion reaches a computer that is switched
  off or away only when it next connects.
- **Screen and control:** your own paired devices can see and control a shared screen without asking each time while
  **Unattended access** is on, which is the default. The phone shares its screen only after you turn sharing on there.
  Control needs separate permission from the operating system. The device being viewed always shows who is connected, with
  Stop. Windows, Linux and the iPhone end a stream whose pictures are larger than it announced, and Linux gives video only to
  decoders on a short list. Servers never get this access. See [screen sharing](docs/screen-sharing.md).
- **Settings sync** is on by default, and asks before the first sync between two devices. A paired device can turn a feature
  on or off here, and one of your own devices passes that on to your others. It cannot grant a permission, change what one
  device may do, read keys or open the phone's storage. Remote control, Mac actions and screen sharing are never synced:
  you choose them on each device. What a guest, a server, an agent or a device paired by an invite changes stops at the
  device it is paired with, and nothing from a third device goes to it. See
  [settings sync](docs/folders-and-settings-sync.md#86-between-all-of-a-persons-devices-12).

<a id="bridgey-by-round-robin-edition-update-all"></a>

## Update all

One device can ask the devices connected to it to update.

- **The request names nothing to install.** It carries no address, file, version or channel. Each device reads its own
  feed and installs only a newer build that passes its own checks: signer, version, size and SHA-256 on Android, and the
  release key's signature on the other platforms.
- **Only paired devices can ask**, at most once every 30 seconds and five times an hour. **Let paired devices start updates
  on this device** is on by default. Turn it off to refuse every request.
- **One step further.** A device can pass your request on, once, to its own paired devices. That needs a switch on that device
  for the one that asked, off by default. Servers, guests and devices paired by link never have it, and a run that comes back is ignored.
- **A device that gets stuck** is given up on after a few minutes, so it cannot hold up the others.
- **A failed update is not repeated.** A device that starts again on its old version refuses that version until a person
  chooses Retry.
- **Automatic updates of all devices** are on by default for Beta and Nightly, and off for Stable. They wait while a device
  is busy. Paired devices are told only the kind of activity, such as a call, never who or what it involves.
- **`BridgeyMac --update-all`** works only for the user running Bridgey. It goes through a private Unix socket that checks
  the caller's user.

## Guests

A guest is a device you pair for a while, such as a friend's phone. The code check is the same as for any pairing.

- **What a guest can do:** send you files, links and text, and receive what you send. An allow list drops every other
  message as it arrives, before it is read. It also covers what your device sends, so a guest never gets your clipboard,
  notifications or settings.
- **Files** wait for your answer unless you choose **Accept all**. A guest can send 2 GB a file, 200 files and 10 GB in all.
  Links never open by themselves, and text reaches your clipboard only when you copy it. A phone has to be unlocked to
  accept a file or copy a text, and one that arrives while it is locked shows no file name or text.
- **The end** is enforced on your device. The connection closes and the guest's key is deleted, also after a restart or
  sleep. Moving your clock back does not give a guest more time. A file already on its way gets two more minutes.
- **The same network only.** A guest cannot connect over a relay, a tailnet or a public address.

What a hostile guest keeps is what you gave it: the files it received, your device's name and ID, and its address on your
network while it was there. A file you accept can be harmful, as from anyone. Someone who can change your device's clock
while Bridgey is closed could hide a short wait from it, but they already hold your device. The details are in
[docs/protocol.md](docs/protocol.md#draft-guests-guest_draft1).

## Servers and the `bridgey` command

- **A server starts with no access.** The phone gives each server nothing until you turn on each permission. The
  phone treats every device paired by a server's invite link as a server, whatever the link says.
- **Detecting codes on a server** happens only on a server you allow on the phone. The phone sends it a code message only
  while no Mac is reading codes, and accepts one answer within 30 seconds.
- **Pairing over Tailscale** still needs the code on both ends. The new device stays restricted until you choose **Trust as
  my device**. Being on your tailnet grants nothing by itself.
- **Moving files between your own machines** needs a yes on both. Trust by Tailscale account has no code to compare and is
  off unless you turn it on. Read [what your yes means](docs/cli-machines.md#with-tailscale) first.
- **The on-device code model** is fixed in each build by size and SHA-256, so a new model needs a new release.

The design and threat tables are in [docs/mesh-and-codes.md](docs/mesh-and-codes.md).
