# Mac App Store edition

**This edition is not published.** The code builds, and nothing has been submitted to the App Store. It supports files, text clipboard and phone notifications on the local network. The full direct-download app keeps its existing target and features.

Build locally on a Mac with `sh macos/build-store.sh`; use `CONFIGURATION=release` for an optimised bundle. `sh macos/build-store.sh --test` runs the three store boundary checks. CI runs the direct target's checks, then the store checks, packaging and binary/entitlement audit. The resulting ad-hoc signed bundle is `.build/store/debug/Bridgey Store.app` under `macos`.

The `BRIDGEY_DISTRIBUTION=app-store` SwiftPM flavour has an explicit source allowlist and no package dependencies. The two executables share the protocol decoder, integer decoding, pairing message, AES-GCM and protocol 2 commitment/SAS/envelope cryptography. The store has a separate UI and transport dispatcher. Only the three advertised feature families reach it. Other commands from a paired peer are ignored.

The store bundle has a separate identifier (`in.roundrobin.bridgey.store`) and sandbox container. It requires its own pairing; it never imports or overwrites the direct app's pairing state. Its TCP listener advertises an allocated port through Bonjour, allowing both editions to coexist. Pairing requires matching codes, protocol 2, pinned identity verification and a two-minute confirmation deadline. Incoming first pairings require the explicit Allow pairing window and are rate limited. There is one active phone connection.

All three features start off. File sends use the system Open panel; each receive needs an explicit Save panel. Security-scoped access lasts only for the operation. Transfers stream in bounded chunks and verify SHA-256; an existing destination is never overwritten. Partial receives remain in the sandbox and are removed on cancellation. Files have a two-minute inactivity deadline. There is no background folder or arbitrary filesystem access and no persistent external bookmark.

Clipboard sync uses the public pasteboard API while enabled and connected, excluding password-manager/concealed clipboard types. It does not change Handoff preferences. Sending the current clipboard is also available as a button. Notification support displays the phone's notification text with macOS permission; it exposes no reply/action buttons. Clipboard file providers, rich HTML writes, folder browsing, notification actions and remote replies remain in the full edition. No media control, Accessibility/input injection, Handoff preferences, screen/camera, SMS, agents, subprocesses or self-updater is compiled into the store target. Updates come through the Mac App Store.

Still needed before a submission: Apple Distribution signing and provisioning, tests of pairing, transfers, clipboard and notifications in both directions in the sandbox on real devices, screenshots, and the final privacy manifest and labels.

## Why the full app cannot go to the App Store

Apple requires App Sandbox and public APIs ([App Review Guidelines](https://developer.apple.com/app-store/review/guidelines/), 2.4.5 and 2.5.1). The full app does things that do not fit:

- Now-playing information for every player comes from a private framework (`MediaPlayers.swift`).
- Letting Bridgey handle copy and paste changes Handoff's preferences, which belong to another process (`HandoffTakeover.swift`).
- Remote control posts keyboard and mouse events and needs Accessibility (`RemoteInputInjector.swift`).
- Updates come through Sparkle, and store apps must update through the store.

So the store edition is a separate target with fewer features, and the direct download keeps all of them.
