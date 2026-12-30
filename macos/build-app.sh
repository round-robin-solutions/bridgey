#!/bin/sh
set -eu

SDK_PATH="${SDKROOT:-$(xcrun --sdk macosx --show-sdk-path)}"
CACHE_ROOT="${TMPDIR:-/private/tmp}/bridgey-swift-build"
CONFIGURATION="${CONFIGURATION:-debug}"

# A CI worker may have Xcode but no Rust yet. Prepare this declared dependency before the
# packaging build, rather than compiling the app and only then discovering Cargo is absent.
. ../scripts/rr/rust-env.sh
bridgey_prepare_macos_rust "$(cd .. && pwd)" "$CONFIGURATION"

# Round Robin edition settings live in rr-edition.properties at the repository root.
edition_value() {
  value=$(sed -n "s/^$1=//p" ../rr-edition.properties | tail -n 1)
  [ -n "$value" ] || { echo "rr-edition.properties is missing $1" >&2; exit 1; }
  printf '%s' "$value"
}
EDITION_APP_ID=$(edition_value EDITION_APP_ID)
APP_NAME=$(edition_value EDITION_MAC_APP_NAME)
FEED_BASE_URL=$(edition_value UPDATE_FEED_BASE_URL)
APP_PATH=".build/$CONFIGURATION/$APP_NAME.app"

# CI supplies a bounded worker allocation. Ordinary local builds keep SwiftPM's defaults.
set --
if [ -n "${RR_CI_CPU:-}" ]; then
  case "$RR_CI_CPU" in *[!0-9]*) echo "RR_CI_CPU must be a positive integer" >&2; exit 2;; esac
  [ "${#RR_CI_CPU}" -le 3 ] && [ "$RR_CI_CPU" -gt 0 ] || { echo "RR_CI_CPU must be a positive integer" >&2; exit 2; }
  set -- --jobs "$RR_CI_CPU"
fi
# Extra swift build flags from the release script (word-split on purpose, e.g. "--disable-index-store").
# shellcheck disable=SC2086
[ -z "${BRIDGEY_SWIFT_BUILD_FLAGS:-}" ] || set -- "$@" $BRIDGEY_SWIFT_BUILD_FLAGS

env \
  SDKROOT="$SDK_PATH" \
  CLANG_MODULE_CACHE_PATH="$CACHE_ROOT/clang" \
  SWIFTPM_MODULECACHE_OVERRIDE="$CACHE_ROOT/swift" \
  swift build --build-system native -c "$CONFIGURATION" "$@"

rm -rf "$APP_PATH"
mkdir -p "$APP_PATH/Contents/MacOS"
mkdir -p "$APP_PATH/Contents/Resources"
mkdir -p "$APP_PATH/Contents/Frameworks"
cp ".build/$CONFIGURATION/BridgeyMac" "$APP_PATH/Contents/MacOS/BridgeyMac"
cp "Resources/Info.plist" "$APP_PATH/Contents/Info.plist"
PLIST_BUDDY=/usr/libexec/PlistBuddy
"$PLIST_BUDDY" -c "Add :SUFeedURL string $FEED_BASE_URL/appcast.xml" "$APP_PATH/Contents/Info.plist"
# About: the upstream Bridgey release this edition is built on.
"$PLIST_BUDDY" -c "Add :BridgeyUpstreamBase string $(edition_value EDITION_UPSTREAM_BASE)" "$APP_PATH/Contents/Info.plist"
# Codes from messages: the relay (services/otp-proxy). Empty means the switch says "not available".
CODE_RELAY_URL=$(sed -n "s/^OTP_PROXY_URL=//p" ../rr-edition.properties | tail -n 1)
if [ -n "$CODE_RELAY_URL" ]; then
  "$PLIST_BUDDY" -c "Add :BridgeyCodeRelayURL string $CODE_RELAY_URL" "$APP_PATH/Contents/Info.plist"
fi
# Codes from messages > Email accounts: Microsoft sign-in. Empty means the option is hidden.
MICROSOFT_MAIL_CLIENT_ID=$(sed -n "s/^MICROSOFT_MAIL_CLIENT_ID=//p" ../rr-edition.properties | tail -n 1)
if [ -n "$MICROSOFT_MAIL_CLIENT_ID" ]; then
  "$PLIST_BUDDY" -c "Add :BridgeyMicrosoftMailClientID string $MICROSOFT_MAIL_CLIENT_ID" "$APP_PATH/Contents/Info.plist"
fi
# Codes from messages > On this Mac: the model manifest (updates without an app update), and the
# only place model files may come from.
# Connect anywhere: the control service (docs/connect-anywhere.md). Empty means "no Round Robin service".
CONNECT_CONTROL_URL=$(sed -n "s/^CONNECT_CONTROL_URL=//p" ../rr-edition.properties | tail -n 1)
if [ -n "$CONNECT_CONTROL_URL" ]; then
  "$PLIST_BUDDY" -c "Add :BridgeyConnectControlURL string $CONNECT_CONTROL_URL" "$APP_PATH/Contents/Info.plist"
fi
# Optional accounts and Continue with Tailscale: at 0 the app has none of it (Edition.accountsEnabled).
if [ "$(edition_value ACCOUNTS_ENABLED)" = 1 ]; then
  "$PLIST_BUDDY" -c "Add :BridgeyAccountsEnabled bool true" "$APP_PATH/Contents/Info.plist"
fi
# The sign-in service and the box service. While either is empty, Google and email are hidden and Continue with Tailscale still
# works.
ACCOUNTS_SIGN_IN_URL=$(sed -n "s/^ACCOUNTS_SIGN_IN_URL=//p" ../rr-edition.properties | tail -n 1)
ACCOUNTS_BOX_URL=$(sed -n "s/^ACCOUNTS_BOX_URL=//p" ../rr-edition.properties | tail -n 1)
if [ -n "$ACCOUNTS_SIGN_IN_URL" ] && [ -n "$ACCOUNTS_BOX_URL" ]; then
  "$PLIST_BUDDY" -c "Add :BridgeyAccountsAuthURL string $ACCOUNTS_SIGN_IN_URL" "$APP_PATH/Contents/Info.plist"
  "$PLIST_BUDDY" -c "Add :BridgeyAccountsURL string $ACCOUNTS_BOX_URL" "$APP_PATH/Contents/Info.plist"
fi
CODE_MODEL_MANIFEST_URL=$(edition_value OTP_MODEL_MANIFEST_URL)
ASSET_URL_PREFIX=$(edition_value UPDATE_ASSET_URL_PREFIX)
"$PLIST_BUDDY" -c "Add :BridgeyCodeModelManifestURL string $CODE_MODEL_MANIFEST_URL" "$APP_PATH/Contents/Info.plist"
"$PLIST_BUDDY" -c "Add :BridgeyAssetURLPrefix string $ASSET_URL_PREFIX" "$APP_PATH/Contents/Info.plist"
test "$("$PLIST_BUDDY" -c "Print :CFBundleIdentifier" "$APP_PATH/Contents/Info.plist")" = "$EDITION_APP_ID"
# Release builds get their version from scripts/rr (see docs/rr-edition.md).
# Local builds are "<EDITION_NEXT_VERSION>-dev" with build 1, so any published build counts as newer.
"$PLIST_BUDDY" -c "Set :CFBundleShortVersionString ${BRIDGEY_VERSION_NAME:-$(edition_value EDITION_NEXT_VERSION)-dev}" "$APP_PATH/Contents/Info.plist"
if [ -n "${BRIDGEY_BUILD_NUMBER:-}" ]; then
  "$PLIST_BUDDY" -c "Set :CFBundleVersion $BRIDGEY_BUILD_NUMBER" "$APP_PATH/Contents/Info.plist"
fi

# Embed Sparkle (resolved by SwiftPM as a binary framework) and let the
# executable find it inside the bundle.
SPARKLE_FRAMEWORK=".build/$CONFIGURATION/Sparkle.framework"
if [ ! -d "$SPARKLE_FRAMEWORK" ]; then
  SPARKLE_FRAMEWORK=$(find .build/artifacts -path "*macos*/Sparkle.framework" -type d -prune | head -n 1)
fi
[ -d "$SPARKLE_FRAMEWORK" ] || { echo "Sparkle.framework not found; run swift build first" >&2; exit 1; }
ditto "$SPARKLE_FRAMEWORK" "$APP_PATH/Contents/Frameworks/Sparkle.framework"
if ! otool -l "$APP_PATH/Contents/MacOS/BridgeyMac" | grep -q "@executable_path/../Frameworks"; then
  install_name_tool -add_rpath "@executable_path/../Frameworks" "$APP_PATH/Contents/MacOS/BridgeyMac"
fi
# The app must not need llama to start: the framework is for macOS 13.3, the app for 13.0 (LlamaLibrary.swift).
if otool -L "$APP_PATH/Contents/MacOS/BridgeyMac" | grep -q "llama.framework"; then
  echo "error: BridgeyMac links llama.framework, so it would not start before macOS 13.3" >&2
  exit 1
fi
# llama.cpp (MIT) for the on-device code model, also a SwiftPM binary framework. The release
# framework is universal; keep only the architectures the app itself was built for.
LLAMA_FRAMEWORK=".build/$CONFIGURATION/llama.framework"
if [ ! -d "$LLAMA_FRAMEWORK" ]; then
  LLAMA_FRAMEWORK=$(find .build/artifacts -path "*macos*/llama.framework" -type d -prune | head -n 1)
fi
[ -d "$LLAMA_FRAMEWORK" ] || { echo "llama.framework not found; run swift build first" >&2; exit 1; }
ditto "$LLAMA_FRAMEWORK" "$APP_PATH/Contents/Frameworks/llama.framework"
LLAMA_BINARY="$APP_PATH/Contents/Frameworks/llama.framework/Versions/A/llama"
APP_ARCHS=$(lipo -archs "$APP_PATH/Contents/MacOS/BridgeyMac")
if [ "$(lipo -archs "$LLAMA_BINARY")" != "$APP_ARCHS" ]; then
  set --
  for arch in $APP_ARCHS; do set -- "$@" -extract "$arch"; done
  lipo "$LLAMA_BINARY" "$@" -output "$LLAMA_BINARY.thin"
  mv "$LLAMA_BINARY.thin" "$LLAMA_BINARY"
fi
# Connect anywhere core (rust/core, MIT): libbridgey_connect.dylib, loaded with dlopen. Built for this
# Mac's architecture with cargo; without cargo the app still builds and the setting says "not available".
if [ -x "$CARGO_BIN" ]; then
  CARGO_PROFILE=debug
  set -- build -p bridgey-connect --manifest-path ../rust/Cargo.toml --locked
  if [ "$CONFIGURATION" = release ]; then
    CARGO_PROFILE=release
    set -- "$@" --release
  fi
  "$CARGO_BIN" "$@"
  CONNECT_DYLIB="$APP_PATH/Contents/Frameworks/libbridgey_connect.dylib"
  cp "../rust/target/$CARGO_PROFILE/libbridgey_connect.dylib" "$CONNECT_DYLIB"
  install_name_tool -id "@rpath/libbridgey_connect.dylib" "$CONNECT_DYLIB"
  # Codes from email accounts (rust/mail, docs/codes-from-email.md): libbridgey_mail.dylib, loaded the same way.
  set -- build -p bridgey-mail --manifest-path ../rust/Cargo.toml --locked
  if [ "$CONFIGURATION" = release ]; then set -- "$@" --release; fi
  "$CARGO_BIN" "$@"
  MAIL_DYLIB="$APP_PATH/Contents/Frameworks/libbridgey_mail.dylib"
  cp "../rust/target/$CARGO_PROFILE/libbridgey_mail.dylib" "$MAIL_DYLIB"
  install_name_tool -id "@rpath/libbridgey_mail.dylib" "$MAIL_DYLIB"
  # Browser support (rust/browser-host, docs/browser-extensions.md): the native messaging helper browsers start,
  # and the extension IDs it and Settings > Media and actions > Browser extensions allow. Without cargo the setting
  # says "not available".
  set -- build -p bridgey-browser-host --manifest-path ../rust/Cargo.toml --locked
  if [ "$CONFIGURATION" = release ]; then set -- "$@" --release; fi
  "$CARGO_BIN" "$@"
  mkdir -p "$APP_PATH/Contents/Helpers"
  cp "../rust/target/$CARGO_PROFILE/bridgey-browser-host" "$APP_PATH/Contents/Helpers/bridgey-browser-host"
  cp ../extensions/browser/native-host.json "$APP_PATH/Contents/Resources/native-host.json"
elif { [ "$CONFIGURATION" = release ] || [ "${CI:-}" = 1 ]; } && [ "${BRIDGEY_CONNECT_CORE:-}" != skip ]; then
  # A release must never ship without the core; scripts/rr/rust-toolchain.sh mac installs cargo.
  echo "error: cargo not found; release and CI builds need the Connect anywhere core (or BRIDGEY_CONNECT_CORE=skip)" >&2
  exit 1
else
  echo "warning: cargo not found; building without the Connect anywhere core (it will show as not available)" >&2
fi
# The Share extension (Share > Bridgey in every app): a separate sandboxed executable built with swiftc for
# the app's own architectures, signed before the app below. It only hands items to the app.
APPEX="$APP_PATH/Contents/PlugIns/BridgeyShare.appex"
mkdir -p "$APPEX/Contents/MacOS"
cp ShareExtension/Info.plist "$APPEX/Contents/Info.plist"
"$PLIST_BUDDY" -c "Set :CFBundleIdentifier $EDITION_APP_ID.share" "$APPEX/Contents/Info.plist"
for key in CFBundleShortVersionString CFBundleVersion; do
  "$PLIST_BUDDY" -c "Set :$key $("$PLIST_BUDDY" -c "Print :$key" "$APP_PATH/Contents/Info.plist")" "$APPEX/Contents/Info.plist"
done
SHARE_OPT=-Onone
[ "$CONFIGURATION" = release ] && SHARE_OPT=-O
set --
for arch in $APP_ARCHS; do
  xcrun swiftc -sdk "$SDK_PATH" -target "$arch-apple-macos13.0" "$SHARE_OPT" -warnings-as-errors \
    -module-name ShareExtension -parse-as-library -application-extension \
    -module-cache-path "$CACHE_ROOT/share-modules" \
    -Xlinker -e -Xlinker _NSExtensionMain \
    ShareExtension/ShareViewController.swift -o "$CACHE_ROOT/BridgeyShare-$arch"
  set -- "$@" "$CACHE_ROOT/BridgeyShare-$arch"
done
lipo -create "$@" -output "$APPEX/Contents/MacOS/BridgeyShare"
# The bundled model manifest, the licences (About > Licences) and the Gemma notice.
cp Resources/otp-model.json "$APP_PATH/Contents/Resources/otp-model.json"
# Settings > Files > Before sending: the live preview's sample photo (CC BY 4.0, see docs).
cp Resources/send-preview-sample.jpg "$APP_PATH/Contents/Resources/send-preview-sample.jpg"
mkdir -p "$APP_PATH/Contents/Resources/Licences"
cp ../NOTICE "$APP_PATH/Contents/Resources/Licences/NOTICE.txt"
cp ../LICENSE "$APP_PATH/Contents/Resources/Licences/LICENSE.txt"
cp ../licences/*.txt "$APP_PATH/Contents/Resources/Licences/"
# Space Grotesk and Inter (SIL OFL), with their licences.
mkdir -p "$APP_PATH/Contents/Resources/Fonts"
cp Resources/Fonts/*.ttf Resources/Fonts/*-OFL.txt "$APP_PATH/Contents/Resources/Fonts/"
for localization in Resources/*.lproj; do
  [ -d "$localization" ] || continue
  cp -R "$localization" "$APP_PATH/Contents/Resources/"
done
# Shortcuts and Siri: App Intents metadata (Metadata.appintents), which Xcode makes with
# appintentsmetadataprocessor and SwiftPM does not. The compiler writes the .swiftconstvalues it reads next to the
# object files (Package.swift): one for the module in a release build, one per source file in a debug build. A release
# must have it; a debug build without the tool (no full Xcode) works without its actions in Shortcuts.
no_intents() {
  if [ "$CONFIGURATION" = release ] || [ "${CI:-}" = 1 ]; then
    echo "error: $1" >&2
    exit 1
  fi
  echo "warning: $1; Shortcuts will not list Bridgey actions" >&2
}
mkdir -p "$CACHE_ROOT"
CONST_LIST="$CACHE_ROOT/BridgeyMac-constvalues.list"
INTENTS_SOURCES="$CACHE_ROOT/BridgeyMac-sources.list"
find "$PWD/.build/$CONFIGURATION/BridgeyMac.build" -name '*.swiftconstvalues' 2>/dev/null | sort > "$CONST_LIST"
find "$PWD/Sources/BridgeyMac" -name '*.swift' | sort > "$INTENTS_SOURCES"
if [ ! -s "$CONST_LIST" ]; then
  no_intents "the compiler wrote no .swiftconstvalues for App Intents"
elif ! xcrun --find appintentsmetadataprocessor >/dev/null 2>&1; then
  no_intents "appintentsmetadataprocessor is missing (it comes with Xcode)"
else
  XCODE_BUILD=$(xcodebuild -version 2>/dev/null | sed -n 's/^Build version //p')
  if xcrun appintentsmetadataprocessor \
      --toolchain-dir "$(xcode-select -p)/Toolchains/XcodeDefault.xctoolchain" \
      --module-name BridgeyMac --sdk-root "$SDK_PATH" --xcode-version "${XCODE_BUILD:-unknown}" \
      --platform-family macOS --deployment-target 13.0 --bundle-identifier "$EDITION_APP_ID" \
      --target-triple "${APP_ARCHS%% *}-apple-macos13.0" --binary-file "$APP_PATH/Contents/MacOS/BridgeyMac" \
      --source-file-list "$INTENTS_SOURCES" --swift-const-vals-list "$CONST_LIST" \
      --output "$APP_PATH/Contents/Resources" --compile-time-extraction --deployment-aware-processing \
      --no-app-shortcuts-localization --force >"$CACHE_ROOT/appintents.log" 2>&1; then
    python3 ./check-app-intents.py "$APP_PATH" Sources/BridgeyMac || no_intents "the App Intents metadata is not complete"
  else
    cat "$CACHE_ROOT/appintents.log" >&2
    no_intents "App Intents metadata failed"
  fi
fi
python3 ./create-icns.py \
  "Resources/AppIcon.iconset" \
  "$APP_PATH/Contents/Resources/Bridgey.icns"

# macOS 26 prefers an app icon compiled into Assets.car, while older releases
# still use Bridgey.icns. Build both from the same reviewed source images.
if xcrun --find actool >/dev/null 2>&1; then
  ASSET_CATALOG="$CACHE_ROOT/BridgeyAssets.xcassets"
  APP_ICON_SET="$ASSET_CATALOG/AppIcon.appiconset"
  rm -rf "$ASSET_CATALOG"
  mkdir -p "$APP_ICON_SET"
  cp Resources/AppIcon.iconset/*.png "$APP_ICON_SET/"
  cp Resources/AppIconContents.json "$APP_ICON_SET/Contents.json"
  xcrun actool "$ASSET_CATALOG" \
    --compile "$APP_PATH/Contents/Resources" \
    --platform macosx \
    --minimum-deployment-target 13.0 \
    --app-icon AppIcon \
    --output-partial-info-plist "$CACHE_ROOT/BridgeyAppIcon.plist"
  test -f "$APP_PATH/Contents/Resources/Assets.car"
else
  echo "warning: actool is unavailable; keeping the compatible Bridgey.icns icon only" >&2
fi
# Sign Sparkle's nested code inside-out (Sparkle's documented order), then the
# app itself. No --deep, so the app's entitlements never reach Sparkle's helpers.
#
# Three modes:
#   MACOS_SIGNING_IDENTITY  an Apple-issued identity (Developer ID); timestamped.
#   RR_SIGNING_IDENTITY     SHA-1 of the Round Robin self-signed identity, already in a keychain on
#                           the search list (scripts/rr/build-macos.sh sets this up). The designated
#                           requirement pins the bundle ID and that certificate.
#   neither                 ad-hoc, for local development builds.
SPARKLE_VERSIONED="$APP_PATH/Contents/Frameworks/Sparkle.framework/Versions/B"
if [ -n "${MACOS_SIGNING_IDENTITY:-}" ]; then
  SIGN_MODE=apple
  APP_REQUIREMENT=""
elif [ -n "${RR_SIGNING_IDENTITY:-}" ]; then
  SIGN_MODE=rr
  RR_LEAF=$(printf '%s' "$RR_SIGNING_IDENTITY" | tr 'A-F' 'a-f')
  printf '%s' "$RR_LEAF" | grep -Eq '^[0-9a-f]{40}$' || { echo "RR_SIGNING_IDENTITY must be a SHA-1 fingerprint" >&2; exit 1; }
  APP_REQUIREMENT="=designated => identifier \"$EDITION_APP_ID\" and certificate leaf = H\"$RR_LEAF\""
else
  SIGN_MODE=adhoc
  # Keep an explicit, stable designated requirement for ad-hoc builds. System
  # services such as Notification Center and Local Network privacy otherwise
  # see only a changing code hash after each update and can lose bundle metadata.
  APP_REQUIREMENT="=designated => identifier \"$EDITION_APP_ID\""
fi
sign_code() {
  case "$SIGN_MODE" in
    apple) codesign --force --options runtime --timestamp --sign "$MACOS_SIGNING_IDENTITY" "$@" ;;
    # Apple's timestamp service only serves Apple-issued certificates.
    rr) codesign --force --options runtime --timestamp=none --sign "$RR_LEAF" "$@" ;;
    *) codesign --force --sign - "$@" ;;
  esac
}
for xpc in "$SPARKLE_VERSIONED"/XPCServices/*.xpc; do
  [ -d "$xpc" ] || continue
  sign_code --preserve-metadata=entitlements "$xpc"
done
sign_code "$SPARKLE_VERSIONED/Autoupdate"
sign_code "$SPARKLE_VERSIONED/Updater.app"
sign_code "$APP_PATH/Contents/Frameworks/Sparkle.framework"
sign_code "$APP_PATH/Contents/Frameworks/llama.framework"
if [ -f "$APP_PATH/Contents/Frameworks/libbridgey_connect.dylib" ]; then
  sign_code "$APP_PATH/Contents/Frameworks/libbridgey_connect.dylib"
fi
if [ -f "$APP_PATH/Contents/Frameworks/libbridgey_mail.dylib" ]; then
  sign_code "$APP_PATH/Contents/Frameworks/libbridgey_mail.dylib"
fi
if [ -f "$APP_PATH/Contents/Helpers/bridgey-browser-host" ]; then
  sign_code --identifier "$EDITION_APP_ID.browser-host" "$APP_PATH/Contents/Helpers/bridgey-browser-host"
fi
sign_code --entitlements ShareExtension/Share.entitlements "$APPEX"
if [ -n "$APP_REQUIREMENT" ]; then
  sign_code --entitlements Resources/Bridgey.entitlements --requirements "$APP_REQUIREMENT" "$APP_PATH"
else
  sign_code --entitlements Resources/Bridgey.entitlements "$APP_PATH"
fi
codesign --verify --deep --strict "$APP_PATH"

echo "$APP_PATH"

if [ "${CI:-}" = 1 ] || [ -n "${RR_CI_CPU:-}" ]; then
  /bin/sh ./build-store.sh --test
  /bin/sh ./build-store.sh
fi
