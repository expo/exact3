#!/bin/sh
set -eu

# Build a release ARM64 Android APK for any Exact Contract app using the hybrid HWUI host.
# Usage: ./android/hybrid/build.sh <app-dir> [--out <apk>] [--pkg <package>] [--name <label>] [--profile <web|release|host-dev>] [--core] [--allow-cleartext]

root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
if [ $# -lt 1 ]; then
    echo "usage: $0 <app-dir> [--out <apk>] [--pkg <package>] [--name <label>] [--profile <web|release|host-dev>] [--core] [--allow-cleartext]" >&2
    exit 2
fi

app_dir=$(CDPATH= cd -- "$1" && pwd)
shift
out_apk=""
pkg=""
app_name=""
profile="web"
use_core="0"
allow_cleartext="0"

while [ $# -gt 0 ]; do
    case "$1" in
        --out) out_apk="$2"; shift 2 ;;
        --pkg) pkg="$2"; shift 2 ;;
        --name) app_name="$2"; shift 2 ;;
        --profile) profile="$2"; shift 2 ;;
        --core) use_core="1"; shift ;;
        --allow-cleartext) allow_cleartext="1"; shift ;;
        *) echo "unknown flag: $1" >&2; exit 2 ;;
    esac
done

world_crate=""
if [ -f "$app_dir/app.json" ]; then
    if [ -z "$pkg" ]; then
        pkg=$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("app",{}).get("id") or d.get("id") or "org.exact.app")' "$app_dir/app.json")
    fi
    if [ -z "$app_name" ]; then
        app_name=$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("app",{}).get("name") or d.get("name") or "Exact")' "$app_dir/app.json")
    fi
    world_crate=$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); w=d.get("worlds") or {}; print(w.get("world","") if isinstance(w,dict) else "")' "$app_dir/app.json")
fi
pkg=$(printf '%s' "${pkg:-org.exact.app}" | tr '-' '_')
app_name="${app_name:-Exact}"
out_apk="${out_apk:-$root/target/android/$pkg.apk}"

world_game=""
if [ -n "$world_crate" ]; then
    case "$world_crate" in
        exact-game-plant-life) world_game="plant-life" ;;
        exact-game-drift) world_game="drift" ;;
        exact-game-greybox) world_game="greybox" ;;
        *) echo "unsupported Android world crate: $world_crate" >&2; exit 2 ;;
    esac
fi

host_os=$(uname -s)
case "$host_os" in
    Linux)
        ndk_host="linux-x86_64"
        default_sdk="$HOME/Android/Sdk"
        ;;
    Darwin)
        ndk_host="darwin-x86_64"
        default_sdk="$HOME/Library/Android/sdk"
        ;;
    *)
        echo "unsupported build host OS: $host_os" >&2
        exit 2
        ;;
esac

sdk="${ANDROID_HOME:-$default_sdk}"
build_tools=$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)
platform=$(ls -d "$sdk"/platforms/android-* | sort -V | tail -1)
ndk=$(ls -d "$sdk"/ndk/* | sort -V | tail -1)
api_level="29"
if [ -n "$world_game" ]; then
    api_level="33"
fi
clang="$ndk/toolchains/llvm/prebuilt/$ndk_host/bin/aarch64-linux-android${api_level}-clang"
strip_bin="$ndk/toolchains/llvm/prebuilt/$ndk_host/bin/llvm-strip"

kotlinc="${KOTLINC:-/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/bin/kotlinc}"
if [ ! -x "$kotlinc" ] && [ -x "$HOME/.local/kotlinc/bin/kotlinc" ]; then
    kotlinc="$HOME/.local/kotlinc/bin/kotlinc"
fi
if [ ! -x "$kotlinc" ] && command -v kotlinc >/dev/null 2>&1; then
    kotlinc=$(command -v kotlinc)
fi
kotlin_compiler_jar=""
if [ ! -x "$kotlinc" ] && [ -d "$HOME/.gradle/caches/modules-2/files-2.1/org.jetbrains.kotlin/kotlin-compiler-embeddable" ]; then
    kotlin_compiler_jar=$(ls -1 "$HOME"/.gradle/caches/modules-2/files-2.1/org.jetbrains.kotlin/kotlin-compiler-embeddable/*/*/kotlin-compiler-embeddable-*.jar 2>/dev/null | sort -V | tail -1)
fi
kotlin_stdlib="${KOTLIN_STDLIB:-/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/lib/kotlin-stdlib.jar}"
if [ ! -f "$kotlin_stdlib" ] && [ -x "$kotlinc" ]; then
    kdir=$(CDPATH= cd -- "$(dirname -- "$kotlinc")/.." && pwd)
    if [ -f "$kdir/lib/kotlin-stdlib.jar" ]; then
        kotlin_stdlib="$kdir/lib/kotlin-stdlib.jar"
    fi
fi
if [ ! -f "$kotlin_stdlib" ] && [ -d "$HOME/.gradle/caches/modules-2/files-2.1/org.jetbrains.kotlin/kotlin-stdlib" ]; then
    kotlin_stdlib=$(ls -1 "$HOME"/.gradle/caches/modules-2/files-2.1/org.jetbrains.kotlin/kotlin-stdlib/*/*/kotlin-stdlib-*.jar 2>/dev/null | grep -v -- "-sources\|-javadoc" | sort -V | tail -1)
fi
kotlin_compiler_cp=""
if [ -n "$kotlin_compiler_jar" ]; then
    gradle_cache="$HOME/.gradle/caches/modules-2/files-2.1"
    kotlin_compiler_cp="$kotlin_compiler_jar:$kotlin_stdlib"
    for extra in \
        "$gradle_cache"/org.jetbrains.kotlinx/kotlinx-coroutines-core-jvm/*/*/kotlinx-coroutines-core-jvm-*.jar \
        "$gradle_cache"/org.jetbrains.kotlin/kotlin-script-runtime/*/*/kotlin-script-runtime-*.jar \
        "$gradle_cache"/org.jetbrains.kotlin/kotlin-reflect/*/*/kotlin-reflect-*.jar \
        "$gradle_cache"/org.jetbrains/annotations/*/*/annotations-*.jar; do
        [ -f "$extra" ] || continue
        case "$extra" in *-sources.jar|*-javadoc.jar) continue ;; esac
        kotlin_compiler_cp="$kotlin_compiler_cp:$extra"
    done
fi
r8_jar="${R8_JAR:-/Applications/Android Studio.app/Contents/plugins/android/lib/r8.jar}"
if [ ! -f "$r8_jar" ] && [ -f "$sdk/cmdline-tools/latest/lib/r8.jar" ]; then
    r8_jar="$sdk/cmdline-tools/latest/lib/r8.jar"
fi
android_jar="$platform/android.jar"

out_dir=$(dirname "$out_apk")
mkdir -p "$out_dir" "$root/target/android"
stage=$(mktemp -d "$out_dir/.exact-stage.XXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/assets" "$stage/lib/arm64-v8a" "$stage/unstripped" "$stage/classes" "$stage/dex"

echo "[1/6] Compiling Contract plan from $app_dir/app.contract..."
cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev -p contract --bin contract -- \
    build "$app_dir/app.contract" -o "$stage/assets/app.plan"

echo "[2/6] Building libexact_android.so (aarch64-linux-android, profile=$profile)..."
cat > "$stage/jni.map" <<'MAP'
{
  global:
    Java_exact_android_Native_*;
  local:
    *;
};
MAP
if ! cmp -s "$stage/jni.map" "$root/target/android/jni.map" 2>/dev/null; then
    mv "$stage/jni.map" "$root/target/android/jni.map"
fi
has_images=$(cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev \
    -p exact-core-link --bin exact-core-link -- \
    --has-images "$stage/assets/app.plan")
rustflags="--cfg exact_native -C force-unwind-tables=no -C link-arg=-Wl,--gc-sections -C link-arg=-Wl,--icf=all -C link-arg=-Wl,--no-eh-frame-hdr -C link-arg=-Wl,--pack-dyn-relocs=android+relr -C link-arg=-Wl,--exclude-libs,ALL -C link-arg=-Wl,--version-script=$root/target/android/jni.map -C link-arg=-Wl,-z,max-page-size=16384"
if [ "$has_images" = "1" ]; then
    rustflags="--cfg exact_typography --cfg exact_canvas_images $rustflags"
fi
if [ "$use_core" = "1" ]; then
    echo "      Emitting incremental core links -> $stage/core-links.rs (has_images=$has_images)..."
    link_images_flag=""
    if [ "$has_images" = "1" ]; then
        link_images_flag="--images"
    fi
    # shellcheck disable=SC2086
    cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev \
        -p exact-core-link --bin exact-core-link -- \
        "$stage/assets/app.plan" "$stage/core-links.rs" $link_images_flag
    export EXACT_CORE_LINKS="$stage/core-links.rs"
    rustflags="--cfg exact_core_product $rustflags"
fi
sysroot=$(rustc --print sysroot 2>/dev/null || true)
if [ "$profile" = "web" ] && [ -n "$sysroot" ] && [ -d "$sysroot/lib/rustlib/src/rust/library/std" ]; then
    RUSTC_BOOTSTRAP=1 \
    CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$clang" \
    CC_aarch64_linux_android="$clang" \
    RUSTFLAGS="$rustflags -Zunstable-options -C panic=immediate-abort" \
    cargo build --manifest-path "$root/Cargo.toml" --profile "$profile" \
        --config "profile.${profile}.strip=false" -p exact-android \
        --target aarch64-linux-android -Z build-std=std,panic_abort
else
    CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$clang" \
    CC_aarch64_linux_android="$clang" \
    RUSTFLAGS="$rustflags" \
    cargo build --manifest-path "$root/Cargo.toml" --profile "$profile" \
        --config "profile.${profile}.strip=false" -p exact-android --target aarch64-linux-android
fi

so_path="$root/target/aarch64-linux-android/$profile/libexact_android.so"
cp "$so_path" "$stage/unstripped/libexact_android.so"
if [ -x "$strip_bin" ]; then
    "$strip_bin" --strip-all -o "$stage/lib/arm64-v8a/libexact_android.so" "$stage/unstripped/libexact_android.so"
else
    cp "$stage/unstripped/libexact_android.so" "$stage/lib/arm64-v8a/libexact_android.so"
fi

if [ -n "$world_game" ]; then
    echo "[2b/6] Baking Vulkan shaders and building libexact_surface.so for world=$world_game..."
    printf '%s' "$world_game" > "$stage/assets/world.name"
    if [ -z "${EXACT_SPIRV_VAL:-}" ] && command -v bun >/dev/null 2>&1; then
        eval "$(bun "$root/gpu/scripts/vulkan-environment.mjs")"
    fi
    manifest_sha=""
    if [ "$world_game" = "plant-life" ]; then
        manifest_sha=$(cargo run --offline --manifest-path "$root/game/Cargo.toml" \
            -p exact-game-plant-life --example bake_shaders -- \
            --contract vulkan "$stage/assets/plant-life.shaders" | sed -n 's/^manifest_sha256=//p')
        surface_features="--features plant-life"
    else
        cargo run --offline --manifest-path "$root/game/Cargo.toml" \
            -p exact-game-android --example bake_shaders -- "$stage/assets"
        surface_features=""
    fi
    if [ -n "$manifest_sha" ]; then
        export EXACT_VULKAN_MANIFEST_SHA256="$manifest_sha"
    fi
    CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$clang" \
    CC_aarch64_linux_android="$clang" \
    RUSTFLAGS="--cfg exact_baked_shaders -C link-arg=-Wl,-z,max-page-size=16384" \
    cargo build --offline --manifest-path "$root/game/Cargo.toml" \
        -p exact-game-android-surface $surface_features --release \
        --target aarch64-linux-android \
        --config "$root/toolchain/device/release.toml" \
        --config 'profile.release.overflow-checks=true' \
        --config 'profile.release.panic="unwind"'
    surf_so="$root/game/target/aarch64-linux-android/release/libexact_surface.so"
    cp "$surf_so" "$stage/unstripped/libexact_surface.so"
    if [ -x "$strip_bin" ]; then
        "$strip_bin" --strip-all -o "$stage/lib/arm64-v8a/libexact_surface.so" "$stage/unstripped/libexact_surface.so"
    else
        cp "$stage/unstripped/libexact_surface.so" "$stage/lib/arm64-v8a/libexact_surface.so"
    fi
fi

echo "[3/6] Compiling Kotlin/Java sources..."
kt_sources=""
for f in "$root"/android/hybrid/app/src/main/java/exact/android/*.kt; do
    base=$(basename "$f")
    if [ -n "$world_game" ] && [ "$base" = "ExactWorldHostStub.kt" ]; then
        continue
    fi
    if [ "$has_images" = "1" ] && [ "$base" = "ExactSymbolStub.kt" ]; then
        continue
    fi
    kt_sources="$kt_sources $f"
done
if [ "$has_images" = "1" ]; then
    kt_sources="$kt_sources $root/android/hybrid/app/src/main/java/exact/android/symbols/ExactSymbolRenderer.kt"
fi
if [ -n "$world_game" ]; then
    javac -source 17 -target 17 -cp "$android_jar" -d "$stage/classes" \
        "$root/android/shell/java/dev/exact/shell/ExactWorldSurface.java"
    kt_sources="$kt_sources $root/android/hybrid/app/src/main/java/exact/android/world/ExactWorldHost.kt"
fi
compile_cp="$android_jar:$kotlin_stdlib:$stage/classes"
if [ -n "$kotlin_compiler_jar" ]; then
    # shellcheck disable=SC2086
    java -cp "$kotlin_compiler_cp" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler \
        -jvm-target 17 \
        -no-stdlib \
        -no-reflect \
        -classpath "$compile_cp" \
        -d "$stage/classes" \
        $kt_sources
else
    # shellcheck disable=SC2086
    "$kotlinc" \
        -jvm-target 17 \
        -no-reflect \
        -classpath "$compile_cp" \
        -d "$stage/classes" \
        $kt_sources
fi

echo "[4/6] Packaging DEX & APK..."
class_files=$(find "$stage/classes" -name '*.class' | sort)
if [ -f "$r8_jar" ]; then
    (cd "$stage/classes" && zip -q -r "$stage/app-classes.jar" .)
    java -cp "$r8_jar" com.android.tools.r8.R8 \
        --release \
        --min-api "$api_level" \
        --lib "$android_jar" \
        --pg-conf "$root/android/hybrid/app/proguard-rules.pro" \
        --output "$stage/dex" \
        "$stage/app-classes.jar" \
        "$kotlin_stdlib"
else
    # shellcheck disable=SC2086
    "$build_tools/d8" \
        --release \
        --min-api "$api_level" \
        --lib "$android_jar" \
        --output "$stage/dex" \
        $class_files \
        "$kotlin_stdlib"
fi

if [ -n "$world_game" ]; then
    sed -e "s/EXACT_PACKAGE/$pkg/g" \
        -e "s/EXACT_APP_NAME/$app_name/g" \
        -e 's/android:minSdkVersion="29"/android:minSdkVersion="33"/' \
        -e 's|<uses-permission android:name="android.permission.INTERNET" />|<uses-permission android:name="android.permission.INTERNET" />\n    <uses-feature android:name="android.hardware.vulkan.version" android:version="0x401000" android:required="true" />|' \
        "$root/android/hybrid/app/src/main/AndroidManifest.xml" > "$stage/AndroidManifest.xml"
else
    sed -e "s/EXACT_PACKAGE/$pkg/g" -e "s/EXACT_APP_NAME/$app_name/g" \
        "$root/android/hybrid/app/src/main/AndroidManifest.xml" > "$stage/AndroidManifest.xml"
fi
if [ "$allow_cleartext" = "1" ]; then
    python3 -c 'import pathlib,sys; p=pathlib.Path(sys.argv[1]); s=p.read_text(); p.write_text(s.replace("android:extractNativeLibs=\"false\"", "android:extractNativeLibs=\"false\"\n        android:usesCleartextTraffic=\"true\"", 1))' "$stage/AndroidManifest.xml"
fi

"$build_tools/aapt2" link \
    -I "$android_jar" \
    --manifest "$stage/AndroidManifest.xml" \
    -A "$stage/assets" \
    -0 .shaders \
    -0 .name \
    -o "$stage/unsigned.apk"

(
    cd "$stage"
    cp dex/classes*.dex .
    zip -q -0 -u unsigned.apk classes*.dex
    zip -q -0 -u unsigned.apk lib/arm64-v8a/libexact_android.so
    if [ -f lib/arm64-v8a/libexact_surface.so ]; then
        zip -q -0 -u unsigned.apk lib/arm64-v8a/libexact_surface.so
    fi
)

"$build_tools/zipalign" -f -P 16 4 "$stage/unsigned.apk" "$stage/aligned.apk"

keystore="$root/target/android/debug.keystore"
if [ ! -f "$keystore" ]; then
    keytool -genkeypair -v -keystore "$stage/debug.keystore" -storepass android -keypass android \
        -alias exact -keyalg RSA -keysize 2048 -validity 10000 \
        -dname "CN=Exact,O=Exact,C=US" >/dev/null 2>&1
    mv -n "$stage/debug.keystore" "$keystore" 2>/dev/null || true
fi

echo "[5/6] Signing staged APK (v2/v3 only)..."
"$build_tools/apksigner" sign \
    --v1-signing-enabled false \
    --ks "$keystore" \
    --ks-pass pass:android \
    --ks-key-alias exact \
    --key-pass pass:android \
    --out "$stage/signed.apk" \
    "$stage/aligned.apk"

echo "[6/6] Verifying staged APK (exact-android-tool verify-hybrid)..."
set -- \
    verify-hybrid "$stage/signed.apk" \
    --app-dir "$app_dir" \
    --package "$pkg" \
    --unstripped-android "$stage/unstripped/libexact_android.so"
if [ -n "$world_game" ]; then
    set -- "$@" --unstripped-surface "$stage/unstripped/libexact_surface.so"
fi
if [ "$allow_cleartext" = "1" ]; then
    set -- "$@" --allow-cleartext
fi
cargo run --quiet --offline --manifest-path "$root/Cargo.toml" --profile host-dev \
    -p exact-android-tool --bin exact-android-tool -- "$@"

mv "$stage/signed.apk" "$out_apk"
ls -lh "$out_apk" "$stage/lib/arm64-v8a/"*.so "$stage/dex/classes.dex"
