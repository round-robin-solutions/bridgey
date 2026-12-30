# Releasing Bridgey

Round Robin's releases are made by the scripts in `scripts/rr/`, run by a maintainer. A contributor does not need any of
this to send a change. It is here because the scripts and the feeds are part of the project, and for anyone publishing
an edition of their own.

Versions look like 1.0.0, 1.0.0-beta.2 and 1.0.0-nightly.YYYYMMDD ([rr-edition.md](rr-edition.md#versions)). Every beta
and stable release is in [CHANGELOG.md](../CHANGELOG.md).

```sh
python3 scripts/rr/cut-release.py beta --notes-file notes.md --push   # next beta of EDITION_NEXT_VERSION
python3 scripts/rr/cut-release.py promote --push                      # Stable: the newest beta becomes the release
```

Leave out `--push` to see the tag, the notes and the changelog entry first. Pushing the tag starts the release, which
builds, publishes and updates the feeds ([rr-edition.md](rr-edition.md#releasing)).

## Update all

Update all on a device starts each connected device's own updater, so a release reaches it only
once its channel feed is published. Build numbers (Android `versionCode`, macOS
`CFBundleVersion`) must grow with every release on every channel: a device compares the build it
was installing with the build it restarts on, and reports "Update didn't apply" when they match.

### After publishing: update every device

Devices with **Update all devices automatically** on find a new build on their own within 30 minutes
on Beta and Nightly (6 hours on Stable). To update your own devices at once, run this on a Mac on the channel you
published, after the feeds are live:

```sh
"/Applications/Bridgey by Round Robin.app/Contents/MacOS/BridgeyMac" --update-all
```

It checks now, then runs Update all on that Mac as an automatic
run: its connected phones update first, the Mac restarts last after a 60-second countdown with Later.
The command hands the request to the running app (starting it if needed), prints the plan, then
`Result: started`, `Result: up to date (...)` or `Result: blocked because ...` (for example a call in
progress on a phone), and exits 0, 3 or 2 (1 for anything else). Blocked means nothing was touched:
run it again later, or leave it to the automatic checks. Add `--json` for the raw answer lines.

## Android

The APK is built without any secret on a CI runner (`scripts/rr/build-android-unsigned.sh`). That job hands over the
unsigned APK, its dependency listing for the SBOM and `release.env`. The publishing job checks the revision, version and
build number, then signs the APK with `scripts/rr/sign-android.sh` (APK Signature Scheme v2 only, as Gradle signs it;
native libraries kept on 16 KB pages).

Every update must be signed with the same key, or phones refuse it. The key's public fingerprint is
`ANDROID_CERT_SHA256` in `rr-edition.properties`.

## Mac

The Mac app is built by `scripts/rr/ci-release-macos.sh`. It is ad-hoc signed or, with `--mac-sign`, signed with a
self-signed certificate ([rr-mac-signing.md](rr-mac-signing.md)). It is not signed with an Apple Developer ID and not
notarised. `macos/build-app.sh` and `macos/package-release.sh` can do both when Apple credentials are present.
Sparkle checks each update against the EdDSA public key in the app.

## Windows

Every release and nightly can carry the Windows app: `Bridgey-RR-<version>-windows-x64-setup.exe` and
`...-arm64-setup.exe` (Inno Setup, `windows/packaging/Bridgey.iss`), in
SHA256SUMS, with a CycloneDX SBOM (`...-Windows.sbom.cdx.json`: the Rust crates `bridgey_core.dll` links for the
Windows target, from `cargo tree`, and the app's NuGet packages) and in the provenance file.

- **Where they're built:** a Windows runner, by `scripts/rr/ci-release-windows.ps1`. The publishing job checks the
  revision and the version name. Without a Windows build, a release goes out as before and the feed keeps its previous
  Windows entry.
- **The feed:** each channel feed gains a `windows` entry next to `android` and `macos` (which keep their fields and
  the legacy names 0.x apps read): `version`, `build` (the Windows job's own build time), `minimumOsBuild`, and per
  architecture `url`, `sha256`, `size` and `edSignature`, an Ed25519 signature made with the Sparkle key that signs the
  Mac's updates.
- **The app:** checks its channel's feed when it opens (at most every six hours, Settings > Updates can turn that off)
  and from Settings. It trusts only downloads under `UPDATE_ASSET_URL_PREFIX`, checks the size, SHA-256 and signature
  (`rust/client/src/update.rs`) before installing, and asks first. Installing runs the new installer silently on the
  app's own folder; it waits for Bridgey to close, replaces the files and opens it again. Builds aren't Authenticode-signed
  yet, so the release key's signature is the check that a download is ours.

A dry run with Windows: put the two installers (`Bridgey-RR-windows-x64-setup.exe` and `...-arm64-setup.exe`, as the
Windows job names them, or build-windows.ps1's versioned names), `release.env`, `windows.build-info` and
`windows-rust-dependencies.txt` in a folder, then

```sh
scripts/rr/release.sh nightly --skip-android --skip-macos --windows-artifacts <folder>
```

leaves the release in `dist/<tag>` without publishing.

## Linux

`scripts/rr/ci-release-linux.sh` builds the .deb and .rpm for x86_64 and aarch64. They join a release, and the feed's
`linux` entry, the same way as the Windows installers.

## Upstream's own workflow

`.github/workflows/release.yml` is upstream Bridgey's release workflow, kept so merges stay simple. It is turned off in
this repository.
