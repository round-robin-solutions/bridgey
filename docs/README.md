# Bridgey documentation

## Using Bridgey

- [Install Bridgey](install.md): every platform, checking a download, updating and uninstalling.
- [User guide](user-guide.md): pairing and every feature.
- [Troubleshooting](troubleshooting.md): problems and fixes.
- [Move files between your own machines](cli-machines.md): the `bridgey` command on Macs and Linux.
- [Set up bridgey on a server](agent-cli-setup.md): let a server or an AI agent reach your phone, with your permission.
- [Compatibility](compatibility.md): which systems and phones work, and what has been tested.
- [Browser extensions](browser-extensions.md): send a page or a link from Chrome, Edge or Firefox.
- [Connect through Tailscale](tailscale-setup.md): use your own private network.
- [File selection shortcuts](file-selection.md): picking several files with the keyboard or mouse.
- [Diagnostics](diagnostics.md): exporting a log for a bug report, and what it leaves out.
- [Local agent codes on Mac](local-agent-codes.md): let programs on your Mac read new one-time codes.

## Developing Bridgey

Start with [CONTRIBUTING.md](../CONTRIBUTING.md). Pages marked **record** say why something was designed the way it was,
at the time. Where a record and the code differ, the code is right.

### Overview

- [Architecture](architecture.md): the parts and the rules between them.
- [Bridgey by Round Robin](rr-edition.md): what differs from upstream, versions, channels, feeds and releases.
- [Five-platform architecture](platform-architecture.md): what is shared, what stays native and what is left.
- [Shared session client](session-client.md): the Rust library behind the Windows, Linux and iOS apps.
- [Bridgey on iPhone and iPad](ios.md): what the unpublished app does and what iOS does not allow.
- [Mac App Store edition](macos-store-edition.md): a smaller build, not published.

### Protocol

- [Protocol](protocol.md): every message and why it works that way.
- [Protocol contract](protocol-contract.md): the tables of messages and fields, generated from `protocol/messages.json`.
- [Protocol v1](protocol-v1.md): what is frozen, and how to add something.

### Connections

- [Reconnecting](reconnect-reliability.md): what brings a dropped connection back, and what it costs.
- [Connect anywhere](connect-anywhere.md) (**record**): connecting away from home, and what each party sees.
- [Connecting in under a second](connect-anywhere-latency.md) (**record**): where the time went.
- [Running the connect servers](connect-anywhere-deploy.md): your own control service and relay.
- [The accounts service](../server/accounts/README.md): what it keeps, and running your own.
- [Mesh pairing and codes without a Mac](mesh-and-codes.md) (**record**): pairing any two devices, and codes on a server.

### Files and settings

- [Folders and settings sync](folders-and-settings-sync.md) (**record**)
- [Phone files, media and folders](files-browse.md) (**record**)
- [Phone files performance](files-browse-performance.md) (**record**)
- [Transfer speed](transfer-speed.md) (**record**): fast transfers, with measurements.
- [Resuming a file](file-resume.md) (**record**)
- [Send to device](phone-share-flow.md): sharing from Android's share sheet.

### Screens, calls, codes and automation

- [Phone and Mac screens](screen-sharing.md): how sharing works, with measurements.
- [Shared screen and control contract](screen-control-core.md)
- [Screen sharing and control decisions](screen-control-decision.md) (**record**): unattended access and its limits.
- [Choosing the Mac you are using](smart-device-routing.md): where phone notifications alert.
- [Quiet media during calls](call-media.md)
- [SMS and call policy](sms-call-policy.md): Android permissions and Google Play's rules.
- [Codes from email](codes-from-email.md) (**record**)
- [Automation and connection health](automation.md): Mac actions, Shortcuts, widgets and tiles.

### The `bridgey` command

- [Agent CLI](agent-cli.md) (**record**): design, exit codes, limits and audit log.
- [Agent wording](agent-cli-wording.md): the words both apps use for server permissions. A test reads this file.

### Security

- [Security testing](security-testing.md): the checks that run.
- [Security and privacy review, 1.0](security-review-1.0.md) (**record**): findings, fixes and what is open.
- [Security review, 0.10](security-review-0.10.md) (**record**)
- [Mac pairing storage and signing](rr-mac-signing.md)

### Testing and releasing

- [Stress tests](testing-stress.md)
- [Upgrade and long-run tests](acceptance-1.0.md)
- [Remote control device test](testing-remote-input.md)
- [Accessibility and localisation](accessibility-l10n-review-1.0.md): what the apps are held to.
- [Upgrades and stored data](upgrade-policy.md): file formats and migrations.
- [Releasing](releasing.md): how a maintainer publishes a release.
