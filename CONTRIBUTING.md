# Contributing to Bridgey

## Report a bug or suggest something

[Open an issue](https://github.com/round-robin-solutions/bridgey/issues/new/choose) and pick a form. Search the open
issues first. Say which version of Bridgey each device has, what the devices are, and the steps that lead to the problem.

Never paste clipboard text, messages, notification text, codes, phone numbers or file names into an issue. If you attach
a diagnostics export, [check it first](docs/diagnostics.md).

Report a security problem [privately](SECURITY.md#reporting-a-vulnerability), never in an issue.

This project is separate from the original [Bridgey](https://github.com/singeol/bridgey), which has its own app, issues
and releases. Report problems with Bridgey by Round Robin here.

## Send a change

1. For anything larger than a small fix, open an issue first so we can agree on the approach.
2. Branch from `rr/main` and open the pull request against `rr/main`. It is the default branch and every release is built
   from it.
3. Keep the pull request to one change. Add a test for each bug you fix.
4. Run the checks below for the parts you touched.

A new feature needs its capabilities, message formats, permissions, privacy effect and failure behaviour written down in
the pull request. Text people read uses British spelling.

Your contribution is licensed under the [MIT licence](LICENSE).

## Where things are

| Folder | What |
| --- | --- |
| `android/` | Android app, Kotlin and Jetpack Compose |
| `macos/` | Mac app, Swift and SwiftUI |
| `windows/` | Windows app, C# and WinUI 3 |
| `linux/` | Linux app, Rust, GTK 4 and libadwaita |
| `ios/` | iPhone and iPad app, not published yet |
| `rust/` | Shared connection core, the session client for Windows, Linux and iOS, and the `bridgey` command |
| `extensions/browser/` | Browser extension |
| `protocol/` | Message list, schemas and test vectors |
| `services/`, `server/` | The codes relay and the connect service |
| `scripts/rr/` | Build and release scripts |

[Architecture](docs/architecture.md) explains how the parts fit together. The
[documentation index](docs/README.md) lists the rest.

## Build and test

Run these from the repository root. The apps include a Rust core, so every build needs Rust.
`scripts/rr/rust-toolchain.sh` installs what is missing with rustup.

### Android

You need JDK 17 and Android SDK 36 with its command-line tools. The first command also installs the Android NDK version
the app uses.

```sh
sh scripts/rr/rust-toolchain.sh android
cd android
./gradlew :app:lintDebug :core:discovery:lintDebug \
  :app:testDebugUnitTest :core:discovery:testDebugUnitTest :app:assembleDebug
```

The app is `android/app/build/outputs/apk/debug/app-debug.apk`.

### Mac

You need macOS 13 or later, Xcode and Swift 5.10 or later.

```sh
sh scripts/rr/rust-toolchain.sh mac
cd macos
swift test -Xswiftc -warnings-as-errors --skip MacTrustRegistryTests
./build-app.sh
open ".build/debug/Bridgey by Round Robin.app"
```

Open the app bundle rather than the bare executable: macOS shows notifications only for the bundle.

### Windows

You need PowerShell 7.2 or later, Rust, the .NET 10 SDK and Visual Studio's C++ build tools. Arm64 builds need more, see
[windows/README.md](windows/README.md#build-and-test).

```powershell
pwsh -NoProfile -File scripts/rr/build-windows.ps1 -Architectures x64 -SkipUiTests
```

Leave out the options to build both architectures and run the UI tests.

### Linux

```sh
scripts/rr/build-linux.sh              # Ubuntu 24.04 or later, with the packages in linux/build/packages.txt
scripts/rr/build-linux.sh --container  # anywhere with Docker
```

### iPhone and iPad

You need a Mac with Xcode and an iOS simulator runtime. See [ios/README.md](ios/README.md).

```sh
scripts/rr/build-ios.sh
```

### The `bridgey` command and the Rust core

```sh
cargo test --manifest-path rust/Cargo.toml -p bridgey-cli
cargo build --manifest-path rust/Cargo.toml -p bridgey-cli
```

Use `-p bridgey-client` for the session client, `-p bridgey-connect` for the connection core and `-p bridgey-mail` for the
mailbox part.

The accounts service needs Docker for its tests: `server/accounts/test.sh`.

### Browser extension, codes relay and scripts

```sh
node --test extensions/browser/test/*.test.js
(cd services/otp-proxy && node --test)
python3 -m unittest discover -s scripts/rr/tests   # needs the cryptography package
```

### Longer fuzz runs

The normal test runs include a short pass of the parser fuzz tests. For a long one:

```sh
(cd android && ./gradlew :app:testDebugUnitTest -Pfuzz=100000)
(cd macos && BRIDGEY_FUZZ_ITERATIONS=100000 swift test -Xswiftc -warnings-as-errors --skip MacTrustRegistryTests)
```

## Protocol changes

Protocol v1 is frozen. Devices on different versions have to keep working together, so a change may only add to it.

- Describe the change in [docs/protocol.md](docs/protocol.md) before you write the code.
- Never change or remove a frozen message, field or test vector. New behaviour gets a new feature key, which starts as a
  draft. [docs/protocol-v1.md](docs/protocol-v1.md) defines what counts as a breaking change.
- Add every new message kind to `protocol/messages.json`.
- When you add a test vector in `protocol/test-vectors/`, make every platform that uses the feature match it in the same
  pull request.
- Check the result. This fails on a breaking change:

```sh
python3 protocol/tools/v1_freeze.py --check
```

## Stored data

A change to a file format or a stored setting needs a migration, a sample of the old format and a test that loads it.
The rules are in [docs/upgrade-policy.md](docs/upgrade-policy.md).

## Privacy rules for code

- Never log clipboard text, notification or message content, codes, file names or keys.
- Trust nothing learned from network discovery until the device has paired and authenticated.
- Ask for a permission only when the person turns on the feature that needs it.
