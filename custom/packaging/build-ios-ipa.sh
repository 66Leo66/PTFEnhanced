#!/usr/bin/env bash
# Build an unsigned, sideloadable arm64 i(Pad)OS .ipa combining our unified Rust staticlib
# (punktfunk-ffi + Skia-free console stubs + custom/client-ui egui + strict no-tun EasyTier)
# with upstream PunktfunkKit (VideoToolbox/Metal, AVAudioEngine, GCMouse/GCKeyboard/Gamepad).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
VERSION="${PTF_VERSION:-0.49.0-ptfenhanced}"
BUILD_NUM="${PTF_BUILD_NUM:-1}"
FEATURES="${EASYTIER_FEATURES:-easytier-embed}"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
STAGE="$TARGET_DIR/ios-xcframework-stage"
DERIVED="$TARGET_DIR/ios-derived"

# Derive a monotonic CFBundleShortVersionString (e.g. 0.49.0-ptfenhanced.11 -> 0.49.0.11)
# so both AltStore and SideStore recognize every release as an in-place upgrade.
BASE_VER="${VERSION%%-*}"
if [[ "$VERSION" =~ \.([0-9]+)$ ]]; then
  IOS_SHORT_VERSION="${BASE_VER}.${BASH_REMATCH[1]}"
else
  IOS_SHORT_VERSION="${BASE_VER}"
fi

echo "==> Using Xcode (version=${VERSION}, short=${IOS_SHORT_VERSION}, build=${BUILD_NUM}):"
xcodebuild -version

echo "==> 1/5 Generating C headers, Apple l10n catalogs & bundling Simplified Chinese OTF..."
cd "$ROOT"
cargo run -q -p gen-headers
bash scripts/gen-l10n-apple.sh

CJK_FONT_CACHE="$TARGET_DIR/fonts/NotoSansSC-Regular.otf"
CJK_FONT_DEST="$ROOT/custom/client-ios/App/Resources/NotoSansSC-Regular.otf"
CJK_FONT_URL="https://raw.githubusercontent.com/notofonts/noto-cjk/main/Sans/SubsetOTF/SC/NotoSansSC-Regular.otf"
mkdir -p "$(dirname "$CJK_FONT_CACHE")" "$(dirname "$CJK_FONT_DEST")"
if [ ! -s "$CJK_FONT_CACHE" ]; then
  echo "    Downloading NotoSansSC-Regular.otf (OFL-1.1 static CFF1 Simplified Chinese)..."
  curl -fsSL --retry 3 --retry-delay 2 "$CJK_FONT_URL" -o "${CJK_FONT_CACHE}.tmp"
  mv "${CJK_FONT_CACHE}.tmp" "$CJK_FONT_CACHE"
fi
MAGIC="$(LC_ALL=C head -c 4 "$CJK_FONT_CACHE")"
if [ "$MAGIC" != "OTTO" ]; then
  echo "ERROR: downloaded NotoSansSC-Regular.otf has unexpected magic header: $MAGIC" >&2
  exit 1
fi
cp "$CJK_FONT_CACHE" "$CJK_FONT_DEST"
ls -lh "$CJK_FONT_DEST"

echo "==> 2/5 Building unified Rust staticlib (aarch64-apple-ios, features=${FEATURES:-none})..."
export IPHONEOS_DEPLOYMENT_TARGET=17.0
export SDKROOT="$(xcrun --sdk iphoneos --show-sdk-path)"
IOS_BINDGEN_ARGS="--sysroot=${SDKROOT} --target=aarch64-apple-ios17.0"
export BINDGEN_EXTRA_CLANG_ARGS_aarch64_apple_ios="$IOS_BINDGEN_ARGS"
env "BINDGEN_EXTRA_CLANG_ARGS_aarch64-apple-ios=${IOS_BINDGEN_ARGS}" \
  cargo build --release -p pf-custom-ios-native \
    --target aarch64-apple-ios \
    ${FEATURES:+--features "$FEATURES"}

echo "==> 3/5 Assembling Skia-free PunktfunkCore.xcframework..."
rm -rf "$STAGE" "$ROOT/clients/apple/PunktfunkCore.xcframework"
mkdir -p "$STAGE/include"
{
  echo "#define PUNKTFUNK_FEATURE_QUIC 1"
  cat "$ROOT/include/punktfunk_core.h"
} > "$STAGE/include/punktfunk_core.h"
cp "$ROOT/include/punktfunk_console.h" "$STAGE/include/"
cat > "$STAGE/include/module.modulemap" <<'EOF'
module PunktfunkCore {
    header "punktfunk_core.h"
    header "punktfunk_console.h"
    export *
}
EOF

xcodebuild -create-xcframework \
  -library "$TARGET_DIR/aarch64-apple-ios/release/libpf_custom_ios_native.a" \
  -headers "$STAGE/include" \
  -output "$ROOT/clients/apple/PunktfunkCore.xcframework"

codesign --force --timestamp=none --sign - "$ROOT/clients/apple/PunktfunkCore.xcframework"

echo "==> 4/5 Generating Xcode project & building unsigned Release iOS app..."
cd "$ROOT/custom/client-ios"
xcodegen generate

rm -rf "$DERIVED"
xcodebuild \
  -project PtfEnhancedIOS.xcodeproj \
  -scheme PtfEnhancedIOS \
  -configuration Release \
  -sdk iphoneos \
  -destination 'generic/platform=iOS' \
  -derivedDataPath "$DERIVED" \
  -skipMacroValidation \
  -skipPackagePluginValidation \
  MARKETING_VERSION="$IOS_SHORT_VERSION" \
  CURRENT_PROJECT_VERSION="$BUILD_NUM" \
  PTF_MARKETING_VERSION="$VERSION" \
  CODE_SIGNING_ALLOWED=NO \
  CODE_SIGNING_REQUIRED=NO \
  CODE_SIGN_IDENTITY="" \
  DEVELOPMENT_TEAM="" \
  build

APP_PATH="$DERIVED/Build/Products/Release-iphoneos/PtfEnhancedIOS.app"
if [ ! -d "$APP_PATH" ]; then
  echo "ERROR: built .app not found at $APP_PATH" >&2
  exit 1
fi
if [ ! -s "$APP_PATH/NotoSansSC-Regular.otf" ]; then
  echo "ERROR: NotoSansSC-Regular.otf was not bundled into $APP_PATH" >&2
  exit 1
fi

# Check the app after Xcode expands build settings and bundles its privacy declarations.
plist="$APP_PATH/Info.plist"
for key in NSMicrophoneUsageDescription NSLocalNetworkUsageDescription NSBluetoothAlwaysUsageDescription; do
  test -n "$(plutil -extract "$key" raw -o - "$plist")"
done
plutil -extract UIApplicationSceneManifest xml1 -o - "$plist" >/dev/null
test "$(plutil -extract CFBundleShortVersionString raw -o - "$plist")" = "$IOS_SHORT_VERSION"
test "$(plutil -extract CFBundleVersion raw -o - "$plist")" = "$BUILD_NUM"
test "$(plutil -extract PTFMarketingVersion raw -o - "$plist")" = "$VERSION"

echo "==> 5/5 Packaging unsigned sideloadable .ipa..."
PKG_DIR="$STAGE/ipa-work"
rm -rf "$PKG_DIR"
mkdir -p "$PKG_DIR/Payload" "$ROOT/dist"
cp -R "$APP_PATH" "$PKG_DIR/Payload/PtfEnhancedIOS.app"
rm -rf "$PKG_DIR/Payload/PtfEnhancedIOS.app/_CodeSignature" \
       "$PKG_DIR/Payload/PtfEnhancedIOS.app/embedded.mobileprovision"

OUT_IPA="$ROOT/dist/ptfenhanced-ios-arm64-${VERSION}.ipa"
rm -f "$OUT_IPA"
(cd "$PKG_DIR" && zip -qry "$OUT_IPA" Payload)

IPA_SIZE="$(wc -c < "$OUT_IPA" | tr -d ' ')"
IPA_SHA256="$(shasum -a 256 "$OUT_IPA" | awk '{print $1}')"
cat > "$ROOT/dist/ios-release-meta.json" <<EOF
{
  "short_version": "${IOS_SHORT_VERSION}",
  "build_version": "${BUILD_NUM}",
  "marketing_version": "${VERSION}",
  "ipa_filename": "ptfenhanced-ios-arm64-${VERSION}.ipa",
  "size": ${IPA_SIZE},
  "sha256": "${IPA_SHA256}",
  "min_os_version": "17.0"
}
EOF

echo "==> Done! Unsigned IPA written to $OUT_IPA"
ls -lh "$OUT_IPA"
cat "$ROOT/dist/ios-release-meta.json"
