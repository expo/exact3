#!/bin/sh
set -eu

# Build a release ARM64 Android APK for any Exact Contract app using the hybrid HWUI host.
# Usage: ./android/hybrid/build.sh <app-dir> [--out <apk>] [--pkg <package>] [--name <label>] [--profile <web|release|host-dev>]

root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
if [ $# -lt 1 ]; then
    echo "usage: $0 <app-dir> [--out <apk>] [--pkg <package>] [--name <label>] [--profile <web|release|host-dev>]" >&2
    exit 2
fi

app_dir=$(CDPATH= cd -- "$1" && pwd)
shift
out_apk=""
pkg=""
app_name=""
profile="web"

while [ $# -gt 0 ]; do
    case "$1" in
        --out) out_apk="$2"; shift 2 ;;
        --pkg) pkg="$2"; shift 2 ;;
        --name) app_name="$2"; shift 2 ;;
        --profile) profile="$2"; shift 2 ;;
        *) echo "unknown flag: $1" >&2; exit 2 ;;
    esac
done

if [ -z "$pkg" ] && [ -f "$app_dir/app.json" ]; then
    pkg=$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("app",{}).get("id") or d.get("id") or "org.exact.app")' "$app_dir/app.json")
fi
if [ -z "$app_name" ] && [ -f "$app_dir/app.json" ]; then
    app_name=$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("app",{}).get("name") or d.get("name") or "Exact")' "$app_dir/app.json")
fi
pkg="${pkg:-org.exact.app}"
app_name="${app_name:-Exact}"
out_apk="${out_apk:-$root/target/android/$pkg.apk}"

sdk="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
build_tools=$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)
platform=$(ls -d "$sdk"/platforms/android-* | sort -V | tail -1)
ndk=$(ls -d "$sdk"/ndk/* | sort -V | tail -1)
clang="$ndk/toolchains/llvm/prebuilt/darwin-x86_64/bin/aarch64-linux-android29-clang"
kotlinc="${KOTLINC:-/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/bin/kotlinc}"
if [ ! -x "$kotlinc" ] && command -v kotlinc >/dev/null 2>&1; then
    kotlinc=$(command -v kotlinc)
fi
kotlin_stdlib="${KOTLIN_STDLIB:-/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/lib/kotlin-stdlib.jar}"
r8_jar="${R8_JAR:-/Applications/Android Studio.app/Contents/plugins/android/lib/r8.jar}"
if [ ! -f "$r8_jar" ] && [ -f "$sdk/cmdline-tools/latest/lib/r8.jar" ]; then
    r8_jar="$sdk/cmdline-tools/latest/lib/r8.jar"
fi
android_jar="$platform/android.jar"

stage="$root/target/android/stage-$pkg"
rm -rf "$stage"
mkdir -p "$stage/assets" "$stage/lib/arm64-v8a" "$stage/classes" "$stage/dex" "$(dirname "$out_apk")"

echo "[1/5] Compiling Contract plan from $app_dir/app.contract..."
cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev -p contract --bin contract -- \
    build "$app_dir/app.contract" -o "$stage/assets/app.plan"

echo "[2/5] Building libexact_android.so (aarch64-linux-android, profile=$profile)..."
cat > "$stage/jni.map" <<'EOF'
{
  global:
    Java_exact_android_Native_*;
  local:
    *;
};
EOF
rustflags="--cfg exact_native -C force-unwind-tables=no -C link-arg=-Wl,--gc-sections -C link-arg=-Wl,--icf=all -C link-arg=-Wl,--no-eh-frame-hdr -C link-arg=-Wl,--pack-dyn-relocs=android+relr -C link-arg=-Wl,--exclude-libs,ALL -C link-arg=-Wl,--version-script=$stage/jni.map -C link-arg=-Wl,-z,max-page-size=16384"
sysroot=$(rustc --print sysroot 2>/dev/null || true)
if [ "$profile" = "web" ] && [ -n "$sysroot" ] && [ -d "$sysroot/lib/rustlib/src/rust/library/std" ]; then
    RUSTC_BOOTSTRAP=1 \
    CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$clang" \
    CC_aarch64_linux_android="$clang" \
    RUSTFLAGS="$rustflags -Zunstable-options -C panic=immediate-abort" \
    cargo build --manifest-path "$root/Cargo.toml" --profile "$profile" -p exact-android \
        --target aarch64-linux-android -Z build-std=std,panic_abort
else
    CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$clang" \
    CC_aarch64_linux_android="$clang" \
    RUSTFLAGS="$rustflags" \
    cargo build --manifest-path "$root/Cargo.toml" --profile "$profile" -p exact-android --target aarch64-linux-android
fi

so_path="$root/target/aarch64-linux-android/$profile/libexact_android.so"
strip_bin="$ndk/toolchains/llvm/prebuilt/darwin-x86_64/bin/llvm-strip"
if [ -x "$strip_bin" ]; then
    "$strip_bin" --strip-all -o "$stage/lib/arm64-v8a/libexact_android.so" "$so_path"
else
    cp "$so_path" "$stage/lib/arm64-v8a/libexact_android.so"
fi

echo "[3/5] Compiling Kotlin sources..."
"$kotlinc" \
    -jvm-target 17 \
    -no-reflect \
    -classpath "$android_jar:$kotlin_stdlib" \
    -d "$stage/classes" \
    "$root"/android/hybrid/app/src/main/java/exact/android/*.kt

echo "[4/5] Packaging DEX & APK..."
if [ -f "$r8_jar" ]; then
    (cd "$stage/classes" && zip -q -r "$stage/app-classes.jar" .)
    java -cp "$r8_jar" com.android.tools.r8.R8 \
        --release \
        --min-api 29 \
        --lib "$android_jar" \
        --pg-conf "$root/android/hybrid/app/proguard-rules.pro" \
        --output "$stage/dex" \
        "$stage/app-classes.jar" \
        "$kotlin_stdlib"
else
    "$build_tools/d8" \
        --release \
        --min-api 29 \
        --lib "$android_jar" \
        --output "$stage/dex" \
        "$stage"/classes/exact/android/*.class \
        "$kotlin_stdlib"
fi

sed -e "s/EXACT_PACKAGE/$pkg/g" -e "s/EXACT_APP_NAME/$app_name/g" \
    "$root/android/hybrid/app/src/main/AndroidManifest.xml" > "$stage/AndroidManifest.xml"

"$build_tools/aapt2" link \
    -I "$android_jar" \
    --manifest "$stage/AndroidManifest.xml" \
    -A "$stage/assets" \
    -o "$stage/unsigned.apk"

(
    cd "$stage"
    cp dex/classes*.dex .
    zip -q -u unsigned.apk classes*.dex
    zip -q -0 -u unsigned.apk lib/arm64-v8a/libexact_android.so
)

"$build_tools/zipalign" -f -P 16 4 "$stage/unsigned.apk" "$stage/aligned.apk"

keystore="$root/target/android/debug.keystore"
if [ ! -f "$keystore" ]; then
    keytool -genkeypair -v -keystore "$keystore" -storepass android -keypass android \
        -alias exact -keyalg RSA -keysize 2048 -validity 10000 \
        -dname "CN=Exact,O=Exact,C=US" >/dev/null 2>&1
fi

echo "[5/5] Signing APK -> $out_apk..."
"$build_tools/apksigner" sign \
    --ks "$keystore" \
    --ks-pass pass:android \
    --ks-key-alias exact \
    --key-pass pass:android \
    --out "$out_apk" \
    "$stage/aligned.apk"

ls -lh "$out_apk" "$stage/lib/arm64-v8a/libexact_android.so" "$stage/dex/classes.dex"
