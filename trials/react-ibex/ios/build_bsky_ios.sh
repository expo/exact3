#!/bin/sh
set -eu

MODE="${1:-device}"
DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
CRATE=$(CDPATH= cd -- "$DIR/.." && pwd)
export RUSTC_WRAPPER=""
export IPHONEOS_DEPLOYMENT_TARGET=17.0

if [ "$MODE" = "sim" ]; then
  RUST_TARGET="aarch64-apple-ios-sim"
  SWIFT_TARGET="arm64-apple-ios17.0-simulator"
  SDK_NAME="iphonesimulator"
  APP="$CRATE/target/ios-sim/BlueskyExact.app"
else
  RUST_TARGET="aarch64-apple-ios"
  SWIFT_TARGET="arm64-apple-ios17.0"
  SDK_NAME="iphoneos"
  APP="$CRATE/target/ios/BlueskyExact.app"
fi

echo "[1/3] Building lean zero-compiler libreact_ibex.a (bsky-app) for $RUST_TARGET..."
cargo build \
  --offline \
  --release \
  --target "$RUST_TARGET" \
  --no-default-features \
  --features ios-embed,bsky-app \
  --manifest-path "$CRATE/Cargo.toml" \
  --lib

LIB="$CRATE/target/$RUST_TARGET/release/libreact_ibex.a"
SDK=$(xcrun --sdk "$SDK_NAME" --show-sdk-path)
rm -rf "$APP"
mkdir -p "$APP"

ASSETS_SRC="${BSKY_ASSETS:-}"
if [ -n "$ASSETS_SRC" ] && [ -d "$ASSETS_SRC" ]; then
  echo "[1.5/3] Copying app assets -> $APP/assets..."
  cp -R "$ASSETS_SRC" "$APP/assets"
fi

mkdir -p /tmp/swift-module-cache /tmp/clang-module-cache
echo "[2/3] Compiling & linking Swift UIKit host (-DBSKY_APP) -> $APP/RNTesterExact..."
xcrun swiftc \
  -O \
  -DBSKY_APP \
  -target "$SWIFT_TARGET" \
  -sdk "$SDK" \
  -module-cache-path /tmp/swift-module-cache \
  -Xcc -fmodules-cache-path=/tmp/clang-module-cache \
  -import-objc-header "$DIR/ReactIbexBridge.h" \
  "$DIR/SvgRenderer.swift" \
  "$DIR/main.swift" \
  "$LIB" \
  -framework UIKit \
  -framework Foundation \
  -framework CoreGraphics \
  -framework QuartzCore \
  -framework AudioToolbox \
  -framework AVFoundation \
  -framework CoreMedia \
  -framework CoreVideo \
  -o "$APP/RNTesterExact"

cp "$DIR/Info.plist" "$APP/Info.plist"
xcrun strip -u -r "$APP/RNTesterExact" || true

echo "[3/3] Binary & bundle size (stripped):"
ls -lh "$APP/RNTesterExact"
du -sh "$APP"
