#!/bin/sh
# Bridgey by Round Robin release: build, checksum, feeds, signed appcast; publish only with --publish.
#
# Usage: scripts/rr/release.sh <stable|beta|nightly> [options]
#   --version V          version name (stable defaults to EDITION_NEXT_VERSION; beta requires it; nightly is generated)
#   --notes-file F       release notes (plain text) for GitHub, the feeds and the appcast
#   --mac-host HOST      build macOS on HOST over ssh (for example: personal)
#   --mac-sign           sign the Mac build with the Round Robin code signing identity (see docs/rr-mac-signing.md)
#   --macos-artifacts D  use an existing <prefix>-macOS.dmg and .zip from D (built by build-macos.sh)
#   --skip-macos         Android only (the channel feed keeps the previous macOS entry)
#   --skip-android       macOS only (the channel feed keeps the previous Android entry)
#   --windows-artifacts D  the Windows x64 and Arm64 installers, release.env, windows.build-info and
#                        windows-rust-dependencies.txt from D (scripts/rr/ci-release-windows.ps1); without it the
#                        channel feed keeps the previous Windows entry
#   --linux-artifacts D  the Linux packages (<prefix>-linux-x86_64.deb and .rpm, and/or -aarch64), release.env and
#                        linux.build-info from D (scripts/rr/ci-release-linux.sh); without it the channel feed keeps
#                        the previous Linux entry (none until Linux ships)
#   --apk FILE           use an existing signed APK instead of building one
#   --android-deps FILE  the Android dependency listing for the SBOM (scripts/rr/android-deps.sh output), instead of
#                        running Gradle for it here (the hosted Android job makes it next to the APK)
#   --now ISO            UTC time the version, build number and tag derive from (default now; the hosted
#                        nightly passes one value to its Android, macOS and publish jobs)
#   --publish            create the GitHub release and update the channel feeds (default: dry run into dist/)
#   --bump-cask          after --publish of a beta, also update the Homebrew cask (stable always does; nightly never;
#                        BRIDGEY_RR_BUMP_CASK=1 does the same). Needs GH_TOKEN with push access to the tap. A
#                        failure only warns: the release stays published. See scripts/rr/bump-cask.py.
#
# Each release also carries the browser extension zips for Chrome, Edge and Firefox (extensions/browser/build.py,
# built here; docs/browser-extensions.md), a CycloneDX SBOM per platform and a provenance file (supplychain.py); all
# of them are listed in SHA256SUMS. Runs on rr-dev-1 (Android build, Sparkle signing key) and drives the Mac
# over ssh. See docs/rr-edition.md.
set -eu
. "$(dirname -- "$0")/common.sh"

CHANNEL=${1:-}
case "$CHANNEL" in stable|beta|nightly) shift ;; *) sed -n '2,24p' "$0"; exit 2 ;; esac
VERSION="" NOTES_FILE="" MAC_HOST="" MAC_ARTIFACTS="" SKIP_MAC=0 SKIP_ANDROID=0 APK_IN="" ANDROID_DEPS_IN="" PUBLISH=0 NOW="" BUMP_CASK=${BRIDGEY_RR_BUMP_CASK:-0} WIN_ARTIFACTS="" LIN_ARTIFACTS=""
while [ $# -gt 0 ]; do
  case "$1" in
    --version) VERSION=$2; shift 2 ;;
    --notes-file) NOTES_FILE=$(cd "$(dirname -- "$2")" && pwd)/$(basename -- "$2"); shift 2 ;;
    --mac-host) MAC_HOST=$2; shift 2 ;;
    --mac-sign) export BRIDGEY_RR_MAC_SIGN=1; shift ;;
    --macos-artifacts) MAC_ARTIFACTS=$2; shift 2 ;;
    --skip-macos) SKIP_MAC=1; shift ;;
    --skip-android) SKIP_ANDROID=1; shift ;;
    --windows-artifacts) WIN_ARTIFACTS=$2; shift 2 ;;
    --linux-artifacts) LIN_ARTIFACTS=$2; shift 2 ;;
    --apk) APK_IN=$2; shift 2 ;;
    --android-deps) ANDROID_DEPS_IN=$2; shift 2 ;;
    --now) NOW=$2; shift 2 ;;
    --publish) PUBLISH=1; shift ;;
    --bump-cask) BUMP_CASK=1; shift ;;
    *) die "unknown option $1" ;;
  esac
done
[ $SKIP_MAC = 1 ] || [ -n "$MAC_HOST" ] || [ -n "$MAC_ARTIFACTS" ] || die "pass --mac-host, --macos-artifacts or --skip-macos"
ED_KEY=${BRIDGEY_RR_SPARKLE_KEY:-$HOME/.config/bridgey-rr/sparkle_ed25519_private.key}
[ $SKIP_MAC = 1 ] && [ -z "$WIN_ARTIFACTS" ] && [ -z "$LIN_ARTIFACTS" ] || [ -f "$ED_KEY" ] || die "Sparkle private key not found at $ED_KEY"

set --
[ -n "$VERSION" ] && set -- "$@" --version "$VERSION"
[ -n "$NOW" ] && set -- "$@" --now "$NOW"
VERSION_ENV=$(python3 "$RR_ROOT/scripts/rr/rrrelease.py" version "$CHANNEL" "$@")
eval "$VERSION_ENV"
export BRIDGEY_VERSION_NAME="$VERSION_NAME" BRIDGEY_BUILD_NUMBER="$BUILD_NUMBER"
DIST="$RR_ROOT/dist/$TAG"
WORK="$DIST/work"
rm -rf "$DIST"
mkdir -p "$WORK"
echo "== $CHANNEL $VERSION_NAME build $BUILD_NUMBER tag $TAG -> $DIST"

set --
if [ $SKIP_ANDROID = 0 ]; then
  if [ -n "$APK_IN" ]; then
    cp "$APK_IN" "$WORK/app-release.apk"
    [ ! -f "$APK_IN.build-info" ] || cp "$APK_IN.build-info" "$WORK/app-release.apk.build-info"
  else
    sh "$RR_ROOT/scripts/rr/build-android.sh" "$WORK/app-release.apk"
  fi
  set -- "$@" --apk "$WORK/app-release.apk"
  [ ! -f "$WORK/app-release.apk.build-info" ] || set -- "$@" --android-build-info "$WORK/app-release.apk.build-info"
  # SBOM input. A listing that fails stops beta and stable; a nightly ships without the Android SBOM.
  if [ -n "$ANDROID_DEPS_IN" ]; then
    [ -s "$ANDROID_DEPS_IN" ] || die "the Android dependency listing $ANDROID_DEPS_IN is empty or missing"
    cp "$ANDROID_DEPS_IN" "$WORK/android-dependencies.txt"
    set -- "$@" --android-deps "$WORK/android-dependencies.txt"
  elif sh "$RR_ROOT/scripts/rr/android-deps.sh" "$WORK/android-dependencies.txt"; then
    set -- "$@" --android-deps "$WORK/android-dependencies.txt"
  elif [ "$CHANNEL" = nightly ]; then
    echo "warning: no Android SBOM in this nightly (the dependency listing failed)" >&2
  else
    die "the Android dependency listing for the SBOM failed"
  fi
fi
if [ $SKIP_MAC = 0 ]; then
  PREFIX=$(edition_value EDITION_ASSET_PREFIX)
  if [ -n "$MAC_HOST" ]; then
    sh "$RR_ROOT/scripts/rr/build-macos-remote.sh" "$MAC_HOST" "$WORK/macos"
    MAC_ARTIFACTS="$WORK/macos"
  fi
  set -- "$@" --dmg "$MAC_ARTIFACTS/$PREFIX-macOS.dmg" --zip "$MAC_ARTIFACTS/$PREFIX-macOS.zip"
  [ ! -f "$MAC_ARTIFACTS/mac.build-info" ] || set -- "$@" --mac-build-info "$MAC_ARTIFACTS/mac.build-info"
fi
if [ -n "$WIN_ARTIFACTS" ]; then
  PREFIX=$(edition_value EDITION_ASSET_PREFIX)
  for arch in x64 arm64; do
    # The Windows job's fixed name, or a build-windows.ps1 installer named for this version.
    setup="$WIN_ARTIFACTS/$PREFIX-windows-$arch-setup.exe"
    [ -f "$setup" ] || setup="$WIN_ARTIFACTS/$PREFIX-$VERSION_NAME-windows-$arch-setup.exe"
    [ -f "$setup" ] || die "no Windows $arch installer ($PREFIX-windows-$arch-setup.exe or $PREFIX-$VERSION_NAME-windows-$arch-setup.exe) in $WIN_ARTIFACTS"
    set -- "$@" --windows-$arch "$setup"
  done
  WIN_BUILD=$( [ -f "$WIN_ARTIFACTS/release.env" ] && env_value "$WIN_ARTIFACTS/release.env" BUILD_NUMBER || true)
  [ -z "$WIN_BUILD" ] || set -- "$@" --windows-build "$WIN_BUILD"
  [ ! -f "$WIN_ARTIFACTS/windows.build-info" ] || set -- "$@" --windows-build-info "$WIN_ARTIFACTS/windows.build-info"
  [ ! -f "$WIN_ARTIFACTS/windows-rust-dependencies.txt" ] || set -- "$@" --windows-deps "$WIN_ARTIFACTS/windows-rust-dependencies.txt"
fi
if [ -n "$LIN_ARTIFACTS" ]; then
  PREFIX=$(edition_value EDITION_ASSET_PREFIX)
  found=0
  for arch in x86_64 aarch64; do
    for ext in deb rpm; do
      # The Linux job's fixed name, or a build-linux.sh package named for this version.
      pkg="$LIN_ARTIFACTS/$PREFIX-linux-$arch.$ext"
      [ -f "$pkg" ] || pkg="$LIN_ARTIFACTS/$PREFIX-$VERSION_NAME-linux-$arch.$ext"
      if [ -f "$pkg" ]; then set -- "$@" --linux-$ext-$arch "$pkg"; found=1; fi
    done
  done
  [ $found = 1 ] || die "no Linux .deb or .rpm in $LIN_ARTIFACTS"
  LIN_BUILD=$( [ -f "$LIN_ARTIFACTS/release.env" ] && env_value "$LIN_ARTIFACTS/release.env" BUILD_NUMBER || true)
  [ -z "$LIN_BUILD" ] || set -- "$@" --linux-build "$LIN_BUILD"
  [ ! -f "$LIN_ARTIFACTS/linux.build-info" ] || set -- "$@" --linux-build-info "$LIN_ARTIFACTS/linux.build-info"
fi
[ -n "$NOTES_FILE" ] && set -- "$@" --notes-file "$NOTES_FILE"
# The browser extension: one source, a zip per browser, standard-library Python only.
python3 "$RR_ROOT/extensions/browser/build.py" --version "$VERSION_NAME" --out "$WORK/browser" >/dev/null
set -- "$@" --browser-extensions "$WORK/browser"

# The Sparkle key signs the Mac zip, the Windows installers and the Linux packages (Ed25519; the apps check it against
# SUPublicEDKey).
if [ $SKIP_MAC = 0 ] || [ -n "$WIN_ARTIFACTS" ] || [ -n "$LIN_ARTIFACTS" ]; then set -- "$@" --ed-key "$ED_KEY"; fi
python3 "$RR_ROOT/scripts/rr/rrrelease.py" assemble --channel "$CHANNEL" --version "$VERSION_NAME" \
  --build "$BUILD_NUMBER" --tag "$TAG" --dist "$DIST" --fetch-previous "$@"
python3 "$RR_ROOT/scripts/rr/rrrelease.py" verify --dist "$DIST"
rm -rf "$WORK"

if [ $PUBLISH = 1 ]; then
  sh "$RR_ROOT/scripts/rr/publish.sh" "$DIST"
  # Homebrew cask: stable always, beta only with --bump-cask, never nightly. It points at the release
  # just published, so it needs a macOS build; a failure here warns and leaves the release as it is.
  case "$CHANNEL" in stable) CASK_WANTED=1 ;; beta) CASK_WANTED=$BUMP_CASK ;; *) CASK_WANTED=0 ;; esac
  if [ "$CASK_WANTED" = 1 ] && [ $SKIP_MAC = 0 ]; then
    if ! python3 "$RR_ROOT/scripts/rr/bump-cask.py" --version "$VERSION_NAME" --push \
      --dmg "$DIST/release/$(edition_value EDITION_ASSET_PREFIX)-$VERSION_NAME-macOS.dmg"; then
      echo "warning: the Homebrew cask was not updated (the release is published); run: python3 scripts/rr/bump-cask.py --tag $TAG --push" >&2
    fi
  fi
else
  echo "Dry run complete. Review $DIST, then publish with: scripts/rr/publish.sh $DIST"
fi
