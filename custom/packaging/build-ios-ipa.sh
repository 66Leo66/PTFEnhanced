#!/usr/bin/env bash
# Build an unsigned, sideloadable arm64 i(Pad)OS .ipa combining our unified Rust staticlib
# (punktfunk-ffi + Skia-free console stubs + custom/client-ui egui + strict no-tun EasyTier)
# with upstream PunktfunkKit (VideoToolbox/Metal, AVAudioEngine, GCMouse/GCKeyboard/Gamepad).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
VERSION="${PTF_VERSION:-0.48.0-ptfenhanced}"
BUILD_NUM="${PTF_BUILD_NUM:-1}"
FEATURES="${EASYTIER_FEATURES:-easytier-embed}"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
STAGE="$TARGET_DIR/ios-xcframework-stage"
DERIVED="$TARGET_DIR/ios-derived"

echo "==> Using Xcode:"
xcodebuild -version

echo "==> 1/5 Generating C headers & Apple l10n catalogs..."
cd "$ROOT"
cargo run -q -p gen-headers
bash scripts/gen-l10n-apple.sh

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
  MARKETING_VERSION="${VERSION%%-*}" \
  CURRENT_PROJECT_VERSION="$BUILD_NUM" \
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
echo "==> Done! Unsigned IPA written to $OUT_IPA"
ls -lh "$OUT_IPA"
