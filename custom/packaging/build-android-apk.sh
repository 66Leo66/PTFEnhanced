#!/usr/bin/env bash
# Build arm64-v8a Android sideload APK combining upstream native decode/audio + custom/client-android egui UI.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
FEATURES="${EASYTIER_FEATURES:-}"

echo "==> Building upstream libpunktfunk_android.so (arm64-v8a, API 29)..."
cargo ndk -t arm64-v8a --platform 29 \
  -o "$ROOT/custom/client-android/app/src/main/jniLibs" \
  build --release -p punktfunk-client-android --features punktfunk-core/enhanced-playback

echo "==> Building custom libpf_custom_android_ui.so (arm64-v8a, API 29, strict no-tun)..."
cargo ndk -t arm64-v8a --platform 29 \
  -o "$ROOT/custom/client-android/app/src/main/jniLibs" \
  build --release -p pf-custom-android-ui ${FEATURES:+--features "$FEATURES"}

echo "==> Assembling Android APK..."
cd "$ROOT/custom/client-android"
gradle assembleRelease

mkdir -p "$ROOT/dist"
cp app/build/outputs/apk/release/*.apk "$ROOT/dist/"
echo "==> Done! APK written under $ROOT/dist/"
