#!/usr/bin/env bash
# Build `libsdui_android.so` + standalone signed APK and launch on Android Emulator/device (macOS/Linux).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
OUT="$ROOT/target/sdui-demo-android"
STAGE="$OUT/stage"
SDK="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
BUILD_TOOLS="$(ls -d "$SDK/build-tools"/* | sort -V | tail -n 1)"
PLATFORM_JAR="$(ls -d "$SDK/platforms"/android-* | sort -V | tail -n 1)/android.jar"
NDK_DIR="$(ls -d "$SDK/ndk"/* | sort -V | tail -n 1)"
HOST_TAG="$(uname -s | tr '[:upper:]' '[:lower:]')-x86_64"
CC_ARM64="$NDK_DIR/toolchains/llvm/prebuilt/$HOST_TAG/bin/aarch64-linux-android35-clang"
ADB="$SDK/platform-tools/adb"
PORT="${EXACT_SDUI_PORT:-8787}"

if [ -z "${JAVA_HOME:-}" ] || [ ! -x "${JAVA_HOME}/bin/javac" ]; then
  for candidate in \
    "/Applications/Android Studio.app/Contents/jbr/Contents/Home" \
    /opt/homebrew/opt/openjdk*/libexec/openjdk.jdk/Contents/Home \
    /Library/Java/JavaVirtualMachines/*/Contents/Home; do
    if [ -x "$candidate/bin/javac" ]; then
      export JAVA_HOME="$candidate"
      break
    fi
  done
fi
if [ -n "${JAVA_HOME:-}" ]; then
  export PATH="$JAVA_HOME/bin:$PATH"
fi

rm -rf "$STAGE"
mkdir -p "$STAGE/res/values" "$STAGE/src/dev/exact/sdui" "$STAGE/src/dev/exact/sduidemo" "$STAGE/classes" "$STAGE/apk/lib/arm64-v8a"

echo "[1/5] Building libsdui_android.so (aarch64-linux-android)..."
# The library is the file Cargo reports for this build.
SO_FILE="$(CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_ARM64" \
  cargo build --locked \
  --manifest-path "$ROOT/Cargo.toml" \
  -p exact-sdui-host \
  --release \
  --example sdui_android \
  --target aarch64-linux-android \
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
' sdui_android .so)"
[ -f "$SO_FILE" ] || { echo "Cargo reported no sdui_android library" >&2; exit 1; }
cp "$SO_FILE" "$STAGE/apk/lib/arm64-v8a/libsdui_android.so"

echo "[2/5] Compiling Android resources + manifest with aapt2..."
cat > "$STAGE/res/values/strings.xml" <<'XML'
<resources><string name="app_name">Exact SDUI Demo</string></resources>
XML
cat > "$STAGE/AndroidManifest.xml" <<'XML'
<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="dev.exact.sduidemo">
  <uses-sdk android:minSdkVersion="26" android:targetSdkVersion="35" />
  <uses-permission android:name="android.permission.INTERNET" />
  <application
      android:label="@string/app_name"
      android:theme="@android:style/Theme.Material.Light.NoActionBar"
      android:usesCleartextTraffic="true"
      android:extractNativeLibs="true">
    <activity android:name=".SduiDemoMainActivity" android:exported="true">
      <intent-filter>
        <action android:name="android.intent.action.MAIN" />
        <category android:name="android.intent.category.LAUNCHER" />
      </intent-filter>
    </activity>
  </application>
</manifest>
XML
"$BUILD_TOOLS/aapt2" compile --dir "$STAGE/res" -o "$STAGE/res.zip"
"$BUILD_TOOLS/aapt2" link -I "$PLATFORM_JAR" --manifest "$STAGE/AndroidManifest.xml" -o "$STAGE/unsigned.apk" "$STAGE/res.zip"

echo "[3/5] Compiling Java bridge + VectorChartView + ExactSduiTreeView + Activity and dexing with d8..."
cp "$ROOT/apps/sdui-demo/android/ExactSduiBridge.java" "$STAGE/src/dev/exact/sdui/ExactSduiBridge.java"
cp "$ROOT/sdui/android/ExactSduiTreeView.java" "$STAGE/src/dev/exact/sdui/ExactSduiTreeView.java"
cp "$ROOT/apps/sdui-demo/android/VectorChartView.java" "$STAGE/src/dev/exact/sduidemo/VectorChartView.java"
cp "$ROOT/apps/sdui-demo/android/SduiDemoMainActivity.java" "$STAGE/src/dev/exact/sduidemo/SduiDemoMainActivity.java"
javac --release 11 -classpath "$PLATFORM_JAR" -d "$STAGE/classes" \
  "$STAGE/src/dev/exact/sdui/ExactSduiBridge.java" \
  "$STAGE/src/dev/exact/sdui/ExactSduiTreeView.java" \
  "$STAGE/src/dev/exact/sduidemo/VectorChartView.java" \
  "$STAGE/src/dev/exact/sduidemo/SduiDemoMainActivity.java"
"$BUILD_TOOLS/d8" --release --min-api 26 --lib "$PLATFORM_JAR" --output "$STAGE/apk" \
  $(find "$STAGE/classes" -name '*.class')

echo "[4/5] Packaging, aligning, and signing SduiDemo.apk..."
cp "$STAGE/unsigned.apk" "$STAGE/raw.apk"
(cd "$STAGE/apk" && zip -q -r "$STAGE/raw.apk" classes.dex && zip -q -0 -r "$STAGE/raw.apk" lib)
"$BUILD_TOOLS/zipalign" -f -p 4 "$STAGE/raw.apk" "$STAGE/aligned.apk"

KEYSTORE="$OUT/debug.keystore"
if [ ! -f "$KEYSTORE" ]; then
  keytool -genkeypair -v -keystore "$KEYSTORE" -storepass android -alias debug \
    -keypass android -keyalg RSA -keysize 2048 -validity 10000 \
    -dname "CN=Exact SDUI Demo,O=Exact,C=US" >/dev/null 2>&1
fi
"$BUILD_TOOLS/apksigner" sign --ks "$KEYSTORE" --ks-pass pass:android --key-pass pass:android \
  --out "$OUT/SduiDemo.apk" "$STAGE/aligned.apk"

echo "[5/5] Installing and launching on Android Emulator/device..."
"$ADB" wait-for-device
"$ADB" reverse "tcp:$PORT" "tcp:$PORT"
"$ADB" install -r "$OUT/SduiDemo.apk"
"$ADB" shell am start -n dev.exact.sduidemo/.SduiDemoMainActivity --es sdui_base_url "http://127.0.0.1:$PORT"
echo "Launched dev.exact.sduidemo on Android -> http://127.0.0.1:$PORT"
