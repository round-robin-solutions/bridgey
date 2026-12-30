# Move files between your own machines

`bridgey` copies files and folders between your Macs and Linux machines from the command line, to and from any folder you
allow. It resumes after a dropped connection and checks every file. You need no SSH keys, no open ports and no account.

```sh
bridgey send report.pdf laptop:Documents      # put a file on the machine called laptop
bridgey get server:logs/today.log .           # fetch one from the machine called server
```

It runs on Linux (x86_64 and aarch64) and on macOS (Apple silicon and Intel), not on Windows. The Bridgey app takes no part:
nothing shows in it, and it need not be installed. This guide is for version 0.4. To reach your phone from a server, see
[Set up bridgey on a server](https://github.com/round-robin-solutions/bridgey/blob/rr/main/docs/agent-cli-setup.md) (`SETUP.md` in the download).

1. [Install](#install) it and run [`bridgey setup`](#setup) on both machines.
2. [Trust](#trust) each machine from the other, with a code or through Tailscale. You do this once.
3. [Send and get files](#commands).

## Install

On each machine:

```sh
curl -fsSL https://github.com/round-robin-solutions/bridgey/releases/download/cli-v0.4.2/install.sh | sh
```

This checks the download against its published SHA-256 and puts `bridgey` in `~/.local/bin`. It does not need root. If your
shell cannot find `bridgey`, add that folder to your `PATH`; the installer prints the line.

To update, run the installer of the
[newest release tagged cli-v](https://github.com/round-robin-solutions/bridgey/releases?q=cli-v&expanded=true), then
`bridgey service install` to restart the service. Do this on all your machines.

## Setup

On each machine:

```sh
bridgey setup
```

It asks up to three things:

1. Whether the machines you trust may put files here and fetch them.
2. The name of this machine. Press Enter to keep the one shown.
3. Whether machines of your Tailscale account may ask to be trusted without a code. It asks only where Tailscale runs, and
   Enter means no.

Then it installs a service that keeps `bridgey` running, and asks about each machine it can see that runs Bridgey and that you
do not trust yet. Run setup as yourself, not as root. Running it again asks nothing it already knows and changes only what you
give as an option.

In a script, or over `ssh` without a terminal, give the answers as options:

```sh
bridgey setup --yes --name "Build server" --trust-tailscale no
```

`--yes` never says yes to Tailscale. Only `--trust-tailscale yes` does that.

On a Linux server the service stops when you log out unless lingering is on. Turn it on once:

```sh
loginctl enable-linger $USER
```

If you have no login session at all, for example after `su`, setup tells you to run this with `sudo` and then to run setup
again.

On a Mac the service starts when you log in at the screen. If you set a Mac up over `ssh` while nobody is logged in there,
setup says so. The service then starts at the next login.

## Trust

Files move only between machines that trust each other. Each machine decides for itself who may reach its files, so you
say yes on both. Pairing alone is not trust.

```sh
bridgey machines                       # your machines, and those that ask or that you can trust
bridgey trust "My laptop"              # it may put files here and fetch them
bridgey trust "My laptop" --read-only      # it may only fetch files from here
bridgey trust "My laptop" --write-only     # it may only put files here
bridgey forget "My laptop"             # end it, or refuse a machine that asks
```

`--read-only` and `--write-only` limit what the other machine may do here. They never change what this machine may do
there. To limit that, run `bridgey trust` with the option on the other machine.

A machine can change the name it gives itself. An ID or a Tailscale name from `bridgey machines` always means one
machine and wins over such a name. If a name could mean two machines, `bridgey` stops and lists the IDs.

Forgetting sticks. A machine you forgot cannot come back or ask again by itself, even with trust by Tailscale on. To let
it back, run `bridgey trust` on the machine that forgot it. If you had paired the two with a code, pair them again first.

### With a code

This works for any two machines:

```sh
bridgey pair                           # on the first machine; it shows a link
bridgey pair --join "LINK"             # on the second, with that link
```

The link works once, for 10 minutes. Both terminals show a six-digit code. Compare them and type `y` on both. Then allow the
other machine to use files, on each side:

```sh
bridgey trust NAME                     # with the name of the other machine
```

If Bridgey cannot tell which device you mean by that name, it shows the ID to use.

If both machines are on your Tailscale network, you can skip the link:

```sh
bridgey pair --allow                   # on the first machine
bridgey pair --to first-machine        # on the second, with the Tailscale name of the first
```

### With Tailscale

Machines of the same Tailscale account can trust each other without a code. You still say yes on both:

1. Run `bridgey setup --trust-tailscale yes` on both, or say yes to that question in setup.
2. Run `bridgey trust NAME` on one of them. It tells you what to run on the other and waits up to 5 minutes for it.
3. Run `bridgey trust NAME` on the other one, with the name of the first.

The order does not matter. After the second yes both trust each other at once.

A machine that has only asked gets nothing: no files, no lists and no connection. `bridgey machines` and `bridgey doctor`
show it with what to run. The request ends after 24 hours. Your own yes is kept as long, so you can finish on the other
machine later. In a script, or with `--json`, `bridgey trust` does not wait. It ends with exit code 0 and
`"state": "waiting"`, or `"state": "trusted"` when both have said yes.

Who can ask:

- Macs and Linux machines signed in to the same Tailscale account, also those you add later. Bridgey must answer on them.
- Not a phone, not another person's machine, and not a machine that someone shared with you.

Know what your yes means. **Someone who controls Bridgey or its port on a machine you approve is that machine.** Tailscale
names the machine that calls but not the program or the user on it. So Bridgey also calls back every Tailscale address of
that machine and asks whether the call was its own:

- While your Bridgey runs there, a container or another user on that machine cannot ask in its name.
- If your Bridgey is stopped there or was never installed, another program can take the port and ask. So before you say
  yes, make sure that Bridgey runs on that machine and that you just used it to ask.
- Once you trust a machine, another program on it cannot take its place, because the key would be a new one.

Leave this off if you share the account. Think twice on a server where other people can log in, and pair it [with a code](#with-a-code) instead.

Bridgey asks the Tailscale on each machine who the other one is and checks the account and the machine's own ID. A name
or an address is never enough. Each Tailscale machine counts as one Bridgey, so a second one on the same machine is
refused. If another program holds Bridgey's port on one of this machine's Tailscale addresses, trust by Tailscale stops
until that is solved. `bridgey doctor` says so.

To turn it off run `bridgey setup --trust-tailscale no`. Machines you already trust stay trusted until you forget them.

### Tagged servers

A tagged machine has no account in Tailscale. Pair it once with a code, or add a rule to your tailnet policy:

```json
{
  "grants": [
    {
      "src": ["you@example.com", "tag:server"],
      "dst": ["you@example.com", "tag:server"],
      "ip":  ["tcp:42461", "udp:42460"],
      "app": {"roundrobin.in/cap/bridgey": [{"trust": true}]}
    }
  ]
}
```

The rule must hold in both directions, because each machine checks the other. Here both names are in `src` and in `dst`.
Both machines still need `--trust-tailscale yes`, and `bridgey trust` on each.

## Commands

Write the other machine and the path there as `MACHINE:PATH`. `MACHINE` is a name from `bridgey machines`, a Tailscale
name or an ID. A path without a slash in front is inside the home folder there.

```sh
bridgey send report.pdf "My laptop:Documents"         # into Documents in the home folder there
bridgey send photos notes.txt server:/srv/backup/     # a folder and a file
bridgey send build.zip --to server:releases/new.zip   # the same with --to, under a new name
bridgey get server:logs/today.log .                   # into this folder
bridgey get "server:My Files" server:notes.txt ~/in/  # two things at once
bridgey ls server:                                    # the home folder there
bridgey ls server:/srv/backup
```

Folders go with everything in them. As with `cp -r`, a source keeps its name when the target is a folder that exists or
ends in a slash. Otherwise the target is its new name. Missing folders are made.

Quote names that have spaces. Write `server:~/x` and not `server:$HOME/x`, because your shell would fill in the home
folder of this machine. A pattern such as `server:*.log` does not work: name the folder and use `--exclude`.

`bridgey send` without a machine sends to your phone, if you have paired one.

| Option for `send` and `get` | What it does |
| --- | --- |
| `--if-exists skip` | Leaves files that are already there, also when they differ |
| `--if-exists replace` | Replaces files that differ |
| `--if-exists rename` | Saves a file that differs under a new name |
| `--exclude GLOB` | Leaves out files and folders with a matching name at any depth, such as `'*.log'` or `node_modules`. Repeat it for more |
| `--silent` | See [Silent](#silent) |
| `--json` | Prints one JSON object at the end |
| `--jsonl` | Prints one JSON line per event, then the result |

Files that are the same on both sides are always skipped. Without `--if-exists` a file that differs is left alone and
reported, and everything else goes.

Ctrl-C or closing the terminal cancels a transfer. If the connection drops, `bridgey` tries for 60 seconds to get it
back. After that it stops with exit code 11, and the same command run again goes on from what arrived. A file shows up
under its name only when it is complete. `bridgey transfers` lists current and recent transfers.

Links and special files inside a folder are not followed or copied. The result counts them. A link that you name
yourself is followed once.

A file that replaces another one keeps the permissions of the old file. New files and folders in the home folder are for
you alone. In any other folder they get the permissions your umask leaves, so a web server can read what you put in
`/srv/site`. A file never becomes setuid or setgid.

### Limits

- One command takes up to 200,000 files and folders and names up to 256 paths.
- One machine may have 8 transfers at once with another. More are refused with exit code 6.
- 2 GiB of the disk always stay free where files arrive. On a disk under 200 GB it is 1%. `inbox.min_free` is for files
  from your phone and does not count here.
- Two names that differ only by letter case or by the form of an accent count as the same name, on Linux too. If a folder
  has both `Makefile` and `makefile`, one of them goes and the other is reported.
- After a crash or a lost connection a hidden file such as `.bridgey-1f0c....part` can stay in the folder. It holds what
  arrived so far. A large file goes on from it if you run the command again within 24 hours. Later Bridgey removes it by
  itself. One of a small file goes with the next transfer into that folder after a day. You can delete them at any time
  when no transfer is running.

### File names with a colon

`bridgey send` reads its last word as a machine when it has a colon and no file here has that name. A word that starts
with `/`, `./`, `../` or `~/` is always a path here. So:

- For a file called `notes:draft`, write `./notes:draft`.
- For a machine when a file here has the same name, use `--to "notes:draft"`.
- For a machine with a colon or a slash in its name, use its ID or its Tailscale name.

## Folders

Your machines may use your home folder here and nothing else, until you add a folder:

```sh
bridgey allow                          # the list
bridgey allow /srv/backup              # add one
bridgey allow --remove /srv/backup     # take it off
```

`/` and system folders such as `/etc`, `/usr` and `/Library` cannot be added as a whole.

Some places in your home folder are closed. No machine can read them, write to them or list them:

- every hidden file and folder at the top, such as `.ssh`, `.config`, `.bashrc` or `.claude`
- `bin`, `go/bin` and `snap`, and on a Mac all of `Library`

Programs keep their passwords, tokens, settings and start files there. Hidden files further down are not closed. A
project's `.git`, `.github`, `.npmrc` or `.env` is open to every machine you trust, and `.env` files often hold passwords.

To open a closed place add it by name, for example `bridgey allow ~/.local/bin`. Then every machine you trust can use it.
Adding `~/.config` opens most of what is in it. The places in it that hold keys, browser data or things that start by
themselves stay closed until you name them too. Bridgey's own `~/.config/bridgey` always stays closed.

A folder outside your home folder is open as a whole, with a few places closed at its top, because it may be a copy of a
home folder: keys such as `.ssh` and `.gnupg`, password stores, browser profiles, start files such as `.bashrc` and
things that start by themselves.

A link that leads out of the allowed folders is refused. These limits protect the machine that is asked. You may send
any file you can read yourself if you name it. When you send a folder the closed places in it stay behind, and the result
says so once. `get` may put files in any folder you name here. Even then, files from the other machine cannot land in a
closed place inside that folder.

The `.git` folder of a project is not blocked, and a hook in it runs when you use Git there. So trust only machines that
you would let run programs here.

## Silent

`--silent` on `send`, `get` and `ls` uses only the way between your machines. It never falls back to the phone or the
app. It asks nothing and shows no progress. A `send` or `get` that works prints nothing, unless you also ask for
`--json` or `--jsonl`. Errors still print and exit codes stay the same.

Silent is not secret. Both machines log the transfer.

## The log

`bridgey audit` shows the log of this machine. For each transfer both machines keep the time, the other machine, the
folder, the number of files, their size, the result and the program that ran the command. The names of the files inside
the folder are not kept. A request that this machine refused is in its log too, with the path that was asked for and the
reason. That is at most 10 lines a minute for each machine. The log stays on the machine, in
`~/.config/bridgey/state/audit.jsonl`.

## When something does not work

Run `bridgey doctor`. It checks the service, the port, the allowed folders, Tailscale and the way to each machine. It
says when Tailscale uses a relay, which is slower, and what usually causes that.

Bridgey uses the best way it finds: the same network, a private network such as Tailscale, a direct connection, or a
relay. Opening these ports in a firewall is optional. After you change one run `bridgey service install`, which restarts the service.

| Port | What for |
| --- | --- |
| UDP 42460 | Direct connections through a firewall. `bridgey config set udp_port` changes it |
| TCP 42461 | Asking to be trusted by Tailscale. It is open only on the machine's Tailscale addresses. `bridgey config set machines.port` changes it, and it must be the same on every machine, because each one calls the other back on it |

- **A transfer to or from a Mac hangs without a message.** macOS may be asking on that Mac's screen whether `bridgey` may use
  a folder such as Documents, Desktop or Downloads. Allow it there.
- **A direct connection is slow or uneven.** On the machine that sends, run `bridgey config set transfers.bbr off` and then
  `bridgey service install`. This goes back to a more careful way of choosing the speed.
- **The other machine is asleep or off.** `bridgey` cannot wake it.

## What it contacts

While it runs, `bridgey` keeps a connection to `connect.roundrobin.in`, Round Robin's service that helps your machines find
each other. When they cannot connect directly, the traffic goes through a relay, run by Cloudflare or by Round Robin.
Everything is encrypted between your machines. These servers see a random key for each machine, its public IP address, and the
timing and size of the traffic, but no file names and no content. More in the
[privacy policy](https://roundrobin.in/bridgey/privacy).

## Exit codes

| Code | `error.code` | Meaning |
| --- | --- | --- |
| 0 | | Done. Files that were already there count as done. Links and closed places that stayed behind are in `left` and `closed` |
| 1 | `failed` | Another failure |
| 2 | `usage`, `not_found`, `too_large` | A wrong option or path |
| 3 | `unreachable` | The machine did not answer |
| 4 | `timeout` | It took too long |
| 5 | `path_blocked`, `path_not_allowed`, `access_denied` | The other machine does not allow this |
| 6 | `rate_limited` | More than 8 transfers at once with one machine. Try again when one has ended |
| 7 | `declined` | You said no |
| 8 | `not_set_up`, `not_trusted`, `not_a_machine`, `unknown_device`, `not_paired` | The machine is not ready for this |
| 9 | `partial`, `transfer_failed`, `insufficient_space` | Some or all files did not go. `error.failed` lists up to 500 of them, and `error.failedMore` counts the rest |
| 10 | `incompatible` | The other machine needs a newer `bridgey` |
| 11 | `interrupted_resumable` | The connection was lost. Run the same command again |
| 12 | `exists` | Everything went except files that differ from the ones there |
| 130 | `interrupted` | You pressed Ctrl-C |

## For AI agents and scripts

Always use `--silent --json` and name the machine:

```sh
bridgey send dist server:releases/ --silent --json
bridgey get server:logs/today.log ./in/ --silent --json
bridgey ls server:releases --silent --json
```

A result looks like this:

```json
{"ok":true,"command":"send","machine":{"id":"5b1c...","name":"server"},"root":"/home/me/releases","files":12,"bytes":3400000,"skipped":0,"renamed":0,"left":0,"closed":[],"failed":[],"route":"tailscale"}
```

An error has the code, a message and often `next`, which says what to do. For codes 9 and 12 it also has the whole
result:

```json
{"ok":false,"command":"send","error":{"code":"not_trusted","message":"...","exit":8,"next":"..."}}
```

- `left` counts links and special files that were not sent. `closed` names up to 20 protected places that stayed behind,
  and `closedMore` counts the rest. Neither is an error, so read them when you need everything.
- Run the same command again after 11. It goes on from what arrived.
- Try 3, 4 and 6 again after a wait, a few times at most.
- After 9 read `error.failed`. Run the command again only if the reasons can pass, and not for `insufficient_space` or a
  blocked path.
- After 12 decide with `--if-exists`. Do not replace files unless you were asked to.
- Do not repeat 2, 5, 8 or 10. A person has to change something first.
- Never run `bridgey setup --trust-tailscale yes`, `bridgey trust` or `bridgey allow` on your own. Those are the
  person's decisions.

Set `BRIDGEY_CALLER`, for example to `claude:website`, so that the log shows who ran the command. Ignore keys in the JSON
that you do not know.

## What 0.4 does not do

- It does not keep folders in sync or watch them for changes.
- It never deletes files on the other machine.
- It does not send what you pipe in, read `.gitignore`, limit the speed or run transfers in the background.
- It does not run commands on the other machine.
- It does not run on Windows.
- It does not send files to other people.

## Remove it

```sh
bridgey service uninstall
rm -rf ~/.config/bridgey ~/.local/bin/bridgey
```

Then run `bridgey forget NAME` on your other machines. If this machine was also paired with a phone, forget it there too. Files you
received stay where they are.
