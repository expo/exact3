#!/bin/sh
set -eu

DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
CRATE=$(CDPATH= cd -- "$DIR/.." && pwd)
export RUSTC_WRAPPER=""
export IPHONEOS_DEPLOYMENT_TARGET=17.0

echo "[1/3] Building lean zero-compiler libreact_ibex.a for aarch64-apple-ios (--release)..."
cargo build \
  --offline \
  --release \
  --target aarch64-apple-ios \
  --no-default-features \
  --features ios-embed \
  --manifest-path "$CRATE/Cargo.toml" \
  --lib

LIB="$CRATE/target/aarch64-apple-ios/release/libreact_ibex.a"
SDK=$(xcrun --sdk iphoneos --show-sdk-path)
APP="$CRATE/target/ios/RNTesterExact.app"
rm -rf "$APP"
mkdir -p "$APP"

ASSETS_SRC="${RN_TESTER_ASSETS:-}"
if [ -n "$ASSETS_SRC" ] && [ -d "$ASSETS_SRC" ]; then
  echo "[1.5/3] Copying RNTester image assets -> $APP/assets..."
  cp -R "$ASSETS_SRC" "$APP/assets"
fi

mkdir -p /tmp/swift-module-cache /tmp/clang-module-cache
echo "[2/3] Compiling & linking Swift UIKit host -> $APP/RNTesterExact..."
xcrun swiftc \
  -O \
  -target arm64-apple-ios17.0 \
  -sdk "$SDK" \
  -module-cache-path /tmp/swift-module-cache \
  -Xcc -fmodules-cache-path=/tmp/clang-module-cache \
  -import-objc-header "$DIR/ReactIbexBridge.h" \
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
size "$APP/RNTesterExact" || true
