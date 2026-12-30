# Set up bridgey on a server

`bridgey` lets scripts and AI agents on a server reach your Android phone: notify you, ask you to approve something, ring the
phone, read its battery, read one-time codes and send files. Each server is its own paired device, and the phone gives it nothing
until you switch each permission on.

You need:

- a machine with Linux (x86_64 or aarch64) or macOS;
- [Bridgey by Round Robin](https://github.com/round-robin-solutions/bridgey/releases/latest) on an Android phone, with **Connect
  away from home** on. It is on by default.

To move files between your own computers and servers you need no phone. Follow
[Move files between your own machines](https://github.com/round-robin-solutions/bridgey/blob/rr/main/docs/cli-machines.md) instead (`MACHINES.md` in the download).

## 1. Install

```sh
curl -fsSL https://github.com/round-robin-solutions/bridgey/releases/download/cli-v0.4.2/install.sh | sh
```

It downloads the build for this machine, checks it against `SHA256SUMS`, and puts `bridgey` in `~/.local/bin`. It does not need
root. Check it with `bridgey --version`. If your shell cannot find it, add that folder to your `PATH`; the installer prints the
line.

To update, run the installer of the
[newest release tagged cli-v](https://github.com/round-robin-solutions/bridgey/releases?q=cli-v&expanded=true), then
`bridgey service install`.

## 2. Pair with the phone

```sh
bridgey pair
```

The phone shows this server under its own name. To pick another, use `bridgey pair --name "Backup server"`.

1. The terminal shows a QR code and a `bridgey://pair#...` link. It works once, for 10 minutes.
2. On the phone, open **Settings > Devices > Pair a new device > Pair a device away from this network**. Scan the code or paste the
   link.
3. Both show a six-digit code. If they match, type `y` in the terminal and tap **Codes match** on the phone. You cannot skip this
   step.

The phone now lists the server with everything off.

Pair each server on its own. Do not copy the files in `~/.config/bridgey` from one server to another.

## 3. Keep it running

```sh
bridgey service install
```

This starts a service that keeps the connection to the phone ready and comes back after a restart. It is a systemd user service on
Linux and a launchd agent on macOS. On a Linux server, also run this once, or the service stops when you log out:

```sh
loginctl enable-linger $USER
```

Without the service, the first command starts a background process that stops after 10 minutes unused. Commands work either way; with
the service they answer faster.

## 4. Check

```sh
bridgey doctor
bridgey grants
```

`doctor` checks the files, the service, Round Robin's connect service, the relays, the clock and the route to each paired device. A
`FAIL` line says what is wrong. A `warn` line can be normal, for example when no relay is needed yet.

`grants` lists what the phone allows this server, and until when:

```
  Send you notifications   On until 15:40 UTC (for 1 hour)
  Read codes               Off
```

## 5. Turn permissions on (on the phone)

Open **Settings > Devices**, choose the server, then **Permissions**. Each switch asks **How long?**: For 1 hour, Today, 7 days, or
Until I turn it off.

| Permission | Lets the server | Name for `grants request` |
| --- | --- | --- |
| Send you files | send files to `Download/Bridgey/<server name>` | `files` |
| Set your clipboard | put text on the phone's clipboard | `clipboard` |
| Ask for your clipboard | ask for it; you tap Send each time | `clipboard_request` |
| Send you notifications | post in "Agent messages" | `notify` |
| Ask you questions | post questions with answer buttons in "Agent questions" | `ask` |
| Ring your phone | ring it (stops by itself after 60 seconds) | `ring` |
| See battery | read the level and charging state | `battery` |
| Read codes | read one-time codes found in your messages and mail | `codes` |
| Detect codes | read code messages when no other device does (section 6) | `codes_detect` |
| Read your notifications | read the notifications on the phone now; it cannot reply or dismiss | `notifications` |

A server can ask for a permission: `bridgey grants request codes --note "for the deploy login"`. It shows as **Waiting for you** on the
phone.

Then, for example:

```sh
bridgey notify "Backup finished" "3.2 GB in 4 minutes"
bridgey ask "Deploy the website?" -o approve=Approve -o deny=Deny --fail-unless approve && ./deploy.sh
bridgey codes --wait 2m --service "GitHub" --json
bridgey send report.pdf
bridgey battery
bridgey ring
```

Add `--json` to any command for one JSON object. The exit codes are in
[the command reference](https://github.com/round-robin-solutions/bridgey/blob/rr/main/docs/agent-cli.md#5-exit-codes). `bridgey COMMAND --help` lists the options.

With more than one phone paired, name one with `-d "Phone name"`, or set it once with `bridgey config set default_device "Phone name"`.

The phone limits each server, for example to 30 notifications, 20 questions and 20 file transfers an hour. Over the limit a command
ends with exit code 6.

### Read codes

Codes come from your Mac: it finds them in the text and mail notifications the phone shows it, and the phone hands them to servers with
Read codes on. So the Mac must be awake and connected to the phone, with **Codes from messages** on. If no Mac is awake, a server can
find them instead (section 6), or the phone can use Cloudflare if you turn that on (**Use Cloudflare for codes**).

`bridgey codes --latest --json` gives the newest code, and `bridgey codes --wait 2m --json` waits for a new one. Reading a code does not use
it up, so two servers that both have the permission can read the same one. Every code a server reads shows in **Activity** on the server's
page on the phone. Codes are never written to disk or logs.

### Read notifications

`bridgey notifications --limit 20 --json` reads the notifications on the phone now, 20 at most. The phone leaves out apps you turned off in
**Notification apps**, Bridgey's own notifications, and secret or silent ongoing ones. **Notification forwarding** must be on.

## Pair with a computer or another server

On a server in your [Tailscale](https://tailscale.com) network (tailnet), `bridgey tailnet` lists the Bridgey devices there.

- **With a Mac:** on the Mac, open **Settings > Devices > Pair a new device** and choose **Allow pairing**. Then run
  `bridgey pair --to <the Mac's Tailscale name>`. Or run `bridgey pair --allow` here, and choose this server on the Mac under "On your
  tailnet".
- **With another server:** run `bridgey pair --allow` on one and `bridgey pair --to <its Tailscale name>` on the other. Without a tailnet,
  run `bridgey pair` on one and `bridgey pair --join "LINK"` on the other. To then send files to any folder and fetch them, see
  [Trust](https://github.com/round-robin-solutions/bridgey/blob/rr/main/docs/cli-machines.md#trust).

Both ends show the same six-digit code; confirm it on both. A Mac gives a server nothing: every feature stays off, and files a server sends to
the Mac app are refused. To move files to and from a Mac, install `bridgey` on the Mac too.

## Files sent to this server

On the phone, open this server's page and tap **Send file**. This needs `bridgey` 0.4.0 or newer. Files land in `~/bridgey-inbox`, and
`bridgey transfers` shows each one and where it was saved.

```sh
bridgey config set inbox.receive off       # refuse files
bridgey config set inbox.dir /srv/inbox    # save them somewhere else
bridgey config set inbox.min_free 10G      # keep this much free, or a share such as 10%
bridgey service install                    # restart the service, so it reads the change
```

Without `inbox.min_free`, a file is refused when it would leave less than 2 GiB or 5% of the disk free, whichever is more.

## 6. Detect codes (optional)

A server can read one-time codes for the phone when no other device does. It uses the same small model as the Mac, on the server itself. It
needs about 300 MB of memory while it reads a code and 253 MB on disk.

1. Build `bridgey` with the model runner; the released builds do not have it. In `rust/` of the
   [source](https://github.com/round-robin-solutions/bridgey), run `cargo build --release -p bridgey-cli --features detect`. This needs cmake,
   a C++ compiler and libclang. If the build cannot find `stdbool.h`, set
   `BINDGEN_EXTRA_CLANG_ARGS=-I/usr/lib/gcc/x86_64-linux-gnu/<version>/include`.
2. Get the model: `bridgey codes model download --accept-terms`. Without `--accept-terms` it prints the Gemma terms it asks you to accept.
   `bridgey codes model status` shows where it stands, and `bridgey codes model remove` stops it at once.
3. On the phone, open the server and switch **Detect codes** on.

From then on, while no other device reads codes and some server has **Read codes** on, the phone sends this server each text message that looks
like it has a code. Both sides log that it happened (`codes.detect` in `bridgey audit`). The text is never stored or logged. Read codes alone
does not give a server your messages.

## Troubleshooting

| Problem | What to do |
| --- | --- |
| `not granted` (exit 5) | Turn the permission on in the server's Permissions on the phone; check with `bridgey grants`. Its time may have ended. |
| `Could not reach` (exit 3) | Is the phone on, with Bridgey running and Connect away from home on? Run `bridgey doctor`. |
| `control service` fails in `doctor` | The server cannot reach `connect.roundrobin.in` on port 443; check the firewall or proxy. |
| `relay` fails in `doctor` | UDP to the relays is blocked. Allow outbound UDP, including port 3478. |
| `clock` fails | Turn on time sync (`timedatectl set-ntp true`). |
| `codes` says that nothing is reading codes | Wake the Mac, and check that it is connected to the phone and that Codes from messages is on. |
| The service stops when you log out | `loginctl enable-linger $USER` |
| The phone's pairing screen times out | Run `bridgey pair` again; a link works once, for 10 minutes. |

Logs are in `journalctl --user -u bridgey` on Linux and `~/.config/bridgey/state/daemon.log` on macOS. `bridgey audit` lists what this server
did. No message text, codes or clipboard content is logged. Settings, keys and trust records are in `~/.config/bridgey/`, readable only by you;
`bridgey config list` shows the settings.

## Uninstall

```sh
bridgey forget "<phone name>"
bridgey service uninstall
rm -rf ~/.config/bridgey ~/.local/bin/bridgey
```

Then **Forget** the server on the phone too. That deletes its trust and its permissions.
