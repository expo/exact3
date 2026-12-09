#!/usr/bin/env bash
# Build and launch the native iOS Exact SDUI Showcase on a booted iOS Simulator (macOS).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
OUT="$ROOT/target/sdui-demo-ios"
BUNDLE="$OUT/SduiDemo.app"
BUNDLE_ID="com.exact.sduidemo"
UDID="${1:-booted}"
SDUI_URL="${EXACT_SDUI_URL:-http://127.0.0.1:8787}"

mkdir -p "$BUNDLE"

echo "[1/5] Building libexact_sdui_host.a for aarch64-apple-ios-sim..."
# The archive is the file Cargo reports for this build.
SDUI_LIB="$(cargo rustc --locked \
  --manifest-path "$ROOT/Cargo.toml" \
  -p exact-sdui-host \
  --release \
  --lib \
  --crate-type staticlib \
  --target aarch64-apple-ios-sim \
  --target-dir "$OUT/rust-target" \
  --message-format=json-render-diagnostics |
  python3 -c '
import json, sys
found = ""
for line in sys.stdin:
    try:
        msg = json.loads(line)
    except ValueError:
        continue
    if msg.get("reason") == "compiler-artifact" and msg.get("target", {}).get("name") == sys.argv[1]:
        for path in msg.get("filenames", ()):
            if path.endswith(sys.argv[2]):
                found = path
print(found, end="")
' exact_sdui_host .a)"
[ -f "$SDUI_LIB" ] || { echo "Cargo reported no exact-sdui-host archive" >&2; exit 1; }

SDK="$(xcrun --sdk iphonesimulator --show-sdk-path)"
TRIPLE="arm64-apple-ios16.0-simulator"

echo "[2/5] Compiling ExactVectors module..."
xcrun --sdk iphonesimulator swiftc \
  -parse-as-library -Osize -whole-module-optimization -swift-version 5 \
  -module-name ExactVectors \
  -sdk "$SDK" -target "$TRIPLE" \
  -emit-library -static \
  -emit-module -emit-module-path "$OUT/ExactVectors.swiftmodule" \
  "$ROOT/apple/vectors/swift/VectorRecord.swift" \
  "$ROOT/apple/vectors/swift/VectorView.swift" \
  -o "$OUT/libExactVectors.a"

echo "[3/5] Compiling SduiBridge.swift + ExactSduiTreeView.swift + SduiDemoViewController.swift + DemoApp.swift..."
xcrun --sdk iphonesimulator swiftc \
  -parse-as-library -O -swift-version 5 \
  -module-name SduiDemo \
  -sdk "$SDK" -target "$TRIPLE" \
  -import-objc-header "$ROOT/sdui/include/exact_sdui.h" \
  -I "$OUT" \
  "$ROOT/sdui/apple/SduiBridge.swift" \
  "$ROOT/sdui/apple/ExactSduiTreeView.swift" \
  "$ROOT/apps/sdui-demo/ios/SduiDemoViewController.swift" \
  "$ROOT/apps/sdui-demo/ios/DemoApp.swift" \
  "$OUT/libExactVectors.a" \
  "$SDUI_LIB" \
  -framework UIKit -framework Foundation -framework CoreGraphics -framework QuartzCore -framework WebKit \
  -liconv \
  -o "$BUNDLE/SduiDemo"

echo "[4/5] Writing Info.plist and ad-hoc signing..."
cat > "$BUNDLE/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key>
  <string>SduiDemo</string>
  <key>CFBundleIdentifier</key>
  <string>com.exact.sduidemo</string>
  <key>CFBundleName</key>
  <string>Exact SDUI Showcase</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>1.0</string>
  <key>CFBundleVersion</key>
  <string>1</string>
  <key>LSRequiresIPhoneOS</key>
  <true/>
  <key>NSAppTransportSecurity</key>
  <dict>
    <key>NSAllowsLocalNetworking</key>
    <true/>
  </dict>
  <key>UIApplicationSceneManifest</key>
  <dict>
    <key>UIApplicationSupportsMultipleScenes</key>
    <false/>
    <key>UISceneConfigurations</key>
    <dict>
      <key>UIWindowSceneSessionRoleApplication</key>
      <array>
        <dict>
          <key>UISceneConfigurationName</key>
          <string>Default Configuration</string>
        </dict>
      </array>
    </dict>
  </dict>
  <key>UILaunchScreen</key>
  <dict/>
</dict>
</plist>
PLIST
codesign --force --sign - "$BUNDLE"

echo "[5/5] Installing and launching on Simulator ($UDID)..."
xcrun simctl terminate "$UDID" "$BUNDLE_ID" >/dev/null 2>&1 || true
xcrun simctl install "$UDID" "$BUNDLE"
SIMCTL_CHILD_EXACT_SDUI_URL="$SDUI_URL" xcrun simctl launch "$UDID" "$BUNDLE_ID"
open -a Simulator >/dev/null 2>&1 || true
echo "Launched $BUNDLE_ID on Simulator ($UDID) -> $SDUI_URL"
