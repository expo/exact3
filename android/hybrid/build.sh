#!/bin/sh
set -eu

# Build a release ARM64 Android APK for any Exact Contract app using the hybrid HWUI host.
# Usage: ./android/hybrid/build.sh <app-dir> [--out <apk>] [--pkg <package>] [--name <label>] [--profile <web|release|host-dev>] [--core] [--tier2] [--allow-cleartext] [--origin <from>=<to>]
# `--origin` sends requests whose URL starts with <from> to <to> instead (a local replay server
# reached through `adb reverse`). It is local-dev only: it needs `--allow-cleartext`, and the
# verifier refuses the rewrite in a release APK. Without it the APK carries no rewrite.

root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
if [ $# -lt 1 ]; then
    echo "usage: $0 <app-dir> [--out <apk>] [--pkg <package>] [--name <label>] [--profile <web|release|host-dev>] [--core] [--tier2] [--allow-cleartext] [--origin <from>=<to>]" >&2
    exit 2
fi

app_dir=$(CDPATH= cd -- "$1" && pwd)
shift
out_apk=""
pkg=""
app_name=""
profile="web"
use_core="0"
force_tier2="0"
allow_cleartext="0"
origin=""
origin_set="0"

while [ $# -gt 0 ]; do
    case "$1" in
        --out) out_apk="$2"; shift 2 ;;
        --pkg) pkg="$2"; shift 2 ;;
        --name) app_name="$2"; shift 2 ;;
        --profile) profile="$2"; shift 2 ;;
        --core) use_core="1"; shift ;;
        --tier2) force_tier2="1"; shift ;;
        --allow-cleartext) allow_cleartext="1"; shift ;;
        --origin) origin="${2-}"; origin_set="1"; shift 2 ;;
        *) echo "unknown flag: $1" >&2; exit 2 ;;
    esac
done
if [ "$origin_set" = "1" ]; then
    if [ "$allow_cleartext" != "1" ]; then
        echo "--origin is a local-dev rewrite; pass it with --allow-cleartext" >&2
        exit 2
    fi
    origin_from="${origin%%=*}"
    origin_to="${origin#*=}"
    case "$origin" in
        *=*) ;;
        *) origin_from="" ;;
    esac
    if [ -z "$origin_from" ] || [ -z "$origin_to" ]; then
        echo "--origin takes <from>=<to> with both sides non-empty, got: '$origin'" >&2
        exit 2
    fi
fi

if [ -f "$app_dir/app.json" ]; then
    if [ -z "$pkg" ]; then
        pkg=$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("app",{}).get("id") or d.get("id") or "org.exact.app")' "$app_dir/app.json")
    fi
    if [ -z "$app_name" ]; then
        app_name=$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("app",{}).get("name") or d.get("name") or "Exact")' "$app_dir/app.json")
    fi
fi
pkg=$(printf '%s' "${pkg:-org.exact.app}" | tr '-' '_')
app_name="${app_name:-Exact}"
out_apk="${out_apk:-$root/target/android/$pkg.apk}"

out_dir=$(dirname -- "$out_apk")
mkdir -p "$out_dir" "$root/target/android"
out_dir=$(CDPATH= cd -P -- "$out_dir" && pwd)
out_apk="$out_dir/$(basename -- "$out_apk")"
stage=$(mktemp -d "$out_dir/.exact-stage.XXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/assets" "$stage/lib/arm64-v8a" "$stage/unstripped" "$stage/classes" "$stage/dex"

# Fail-closed single-"world" app.json parsing + per-app world-table crate generation (LLP 1225.001 D2).
cargo run --quiet --offline --manifest-path "$root/Cargo.toml" --profile host-dev \
    -p exact-android-tool --bin exact-android-tool -- \
    gen-world-table "$app_dir" "$stage/world-table" > "$stage/world-table.meta"

world_crate=$(awk -F= '$1=="world_package"{print $2}' "$stage/world-table.meta")
world_game=$(awk -F= '$1=="world_stem"{print $2}' "$stage/world-table.meta")

run_locked_cdylib_build() {
    lock_file="$1"
    dest_so="$2"
    shift 2
    python3 - "$lock_file" "$dest_so" "$@" <<'PYEOF'
import fcntl, json, os, shutil, subprocess, sys
lock_path, dest_so, *cmd = sys.argv[1:]
os.makedirs(os.path.dirname(lock_path), exist_ok=True)
with open(lock_path, "w") as lf:
    fcntl.flock(lf.fileno(), fcntl.LOCK_EX)
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, text=True)
    found = None
    assert proc.stdout is not None
    for line in proc.stdout:
        try:
            msg = json.loads(line)
        except Exception:
            sys.stdout.write(line)
            continue
        if msg.get("reason") == "compiler-artifact":
            target = msg.get("target", {})
            if "cdylib" in target.get("crate_types", []):
                for fn in msg.get("filenames", []):
                    if fn.endswith(".so"):
                        found = fn
        elif msg.get("reason") == "compiler-message":
            rendered = msg.get("message", {}).get("rendered")
            if rendered:
                sys.stderr.write(rendered)
    rc = proc.wait()
    if rc != 0:
        sys.exit(rc)
    if not found or not os.path.isfile(found):
        sys.stderr.write(f"cargo build produced no cdylib .so artifact (found={found!r})\n")
        sys.exit(1)
    shutil.copyfile(found, dest_so)
PYEOF
}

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

echo "[1/6] Compiling Contract plan from $app_dir/app.contract..."
# `--json` reports refusals and warnings as one value, before the plan-size prose; it is shown
# only when the build refuses.
if ! cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev -p contract --bin contract -- \
    build "$app_dir/app.contract" -o "$stage/assets/app.plan" --json > "$stage/contract.json"; then
    cat "$stage/contract.json" >&2
    exit 1
fi
if [ "$origin_set" = "1" ]; then
    printf '%s\n%s\n' "$origin_from" "$origin_to" > "$stage/assets/exact-origin.txt"
fi
cargo run --quiet --offline --manifest-path "$root/Cargo.toml" --profile host-dev \
    -p exact-android-tool --bin exact-android-tool -- \
    gen-launch-exls "$stage/assets/app.plan" "$stage/assets/launch.exls" >/dev/null

echo "[2/6] Building libexact_android.so (aarch64-linux-android, profile=$profile)..."
has_images=$(cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev \
    -p exact-core-link --bin exact-core-link -- \
    --has-images "$stage/assets/app.plan")
has_clock=$(cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev \
    -p exact-core-link --bin exact-core-link -- \
    --has-clock "$stage/assets/app.plan")
has_video=$(cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev \
    -p exact-core-link --bin exact-core-link -- \
    --has-video "$stage/assets/app.plan")
has_fonts=$(cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev \
    -p exact-core-link --bin exact-core-link -- \
    --has-fonts "$stage/assets/app.plan")
has_font_typography=$(cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev \
    -p exact-core-link --bin exact-core-link -- \
    --has-font-typography "$stage/assets/app.plan")
has_color_scheme=$(cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev \
    -p exact-core-link --bin exact-core-link -- \
    --has-color-scheme "$stage/assets/app.plan")
has_dialogs=$(cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev \
    -p exact-core-link --bin exact-core-link -- \
    --has-dialogs "$stage/assets/app.plan")
has_native_views=$(cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev \
    -p exact-core-link --bin exact-core-link -- \
    --has-native-views "$stage/assets/app.plan")
if [ "$has_fonts" != "1" ] && [ -d "$app_dir/assets/fonts" ] && [ ! -L "$app_dir/assets/fonts" ]; then
    if find "$app_dir/assets/fonts" -maxdepth 4 -type f \( -iname '*.ttf' -o -iname '*.otf' \) -print -quit 2>/dev/null | grep -q .; then
        has_fonts="1"
    fi
fi
if [ "$has_fonts" = "1" ]; then
    cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev \
        -p exact-core-link --bin exact-core-link -- \
        --font-stacks "$stage/assets/app.plan" "$stage/assets/font-stacks.json" >/dev/null
fi
has_tier2=$(cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev \
    -p exact-core-link --bin exact-core-link -- \
    --tier2-text "$stage/assets/app.plan")
if [ "$force_tier2" = "1" ]; then
    has_tier2="1"
fi
rustflags="--cfg exact_native -C force-unwind-tables=no -C link-arg=-Wl,--gc-sections -C link-arg=-Wl,--icf=all -C link-arg=-Wl,--no-eh-frame-hdr -C link-arg=-Wl,--pack-dyn-relocs=android+relr -C link-arg=-Wl,--use-android-relr-tags -C link-arg=-Wl,--exclude-libs,ALL -C link-arg=-Wl,-z,max-page-size=16384"
if [ "$has_images" = "1" ]; then
    rustflags="--cfg exact_typography --cfg exact_canvas_images $rustflags"
fi
if [ "$has_fonts" = "1" ] || [ "$has_font_typography" = "1" ]; then
    rustflags="--cfg exact_typography $rustflags"
fi
if [ "$has_color_scheme" = "1" ]; then
    rustflags="--cfg exact_scene_admission $rustflags"
fi
if [ "$has_clock" = "1" ]; then
    rustflags="--cfg exact_clock $rustflags"
fi
if [ "$has_video" = "1" ]; then
    rustflags="--cfg exact_video $rustflags"
fi
if [ "$has_dialogs" = "1" ]; then
    rustflags="--cfg exact_dialogs $rustflags"
fi
if [ "$has_native_views" = "1" ]; then
    rustflags="--cfg exact_native_views $rustflags"
fi
cargo_tier2_flags=""
if [ "$has_tier2" = "1" ]; then
    rustflags="--cfg exact_tier2_text --cfg exact_typography $rustflags"
    cargo_tier2_flags="--features tier2-text"
fi
jni_map_file="$root/target/android/jni.map"
if [ "$has_dialogs" = "1" ]; then
    jni_map_file="$root/target/android/jni-dialogs.map"
    cat > "$stage/jni.map" <<'MAP'
{
  global:
    Java_exact_android_Native_*;
    Java_exact_android_DialogNative_*;
  local:
    *;
};
MAP
else
    cat > "$stage/jni.map" <<'MAP'
{
  global:
    Java_exact_android_Native_*;
  local:
    *;
};
MAP
fi
if ! cmp -s "$stage/jni.map" "$jni_map_file" 2>/dev/null; then
    mv "$stage/jni.map" "$jni_map_file"
fi
rustflags="$rustflags -C link-arg=-Wl,--version-script=$jni_map_file"
if [ "$use_core" = "1" ]; then
    echo "      Emitting incremental core links -> $stage/core-links.rs (has_images=$has_images has_native_views=$has_native_views has_tier2=$has_tier2 has_fonts=$has_fonts has_color_scheme=$has_color_scheme has_dialogs=$has_dialogs)..."
    link_extra_flags=""
    if [ "$has_images" = "1" ]; then
        link_extra_flags="$link_extra_flags --images"
    fi
    if [ "$has_tier2" = "1" ]; then
        link_extra_flags="$link_extra_flags --tier2"
    fi
    # The emitter admits the plan in the device's selection (native tables, typography,
    # image nodes, and Tier-2 inline drivers when the plan uses them): a plain host build
    # links no native table and the product refuses every plan with a native property at
    # boot. Each selection builds in its own directory, apart from the other host builds' flags.
    link_cfg="--cfg exact_native"
    if [ "$has_images" = "1" ]; then
        link_cfg="$link_cfg --cfg exact_typography --cfg exact_canvas_images"
    fi
    if [ "$has_native_views" = "1" ]; then
        link_cfg="$link_cfg --cfg exact_native_views"
    fi
    if [ "$has_fonts" = "1" ] || [ "$has_font_typography" = "1" ]; then
        link_cfg="$link_cfg --cfg exact_typography"
    fi
    if [ "$has_color_scheme" = "1" ]; then
        link_cfg="$link_cfg --cfg exact_scene_admission"
    fi
    if [ "$has_tier2" = "1" ]; then
        link_cfg="$link_cfg --cfg exact_tier2_text --cfg exact_typography"
    fi
    # shellcheck disable=SC2086
    CARGO_TARGET_DIR="$root/target/android/core-link-${has_images}-${has_native_views}-${has_tier2}-${has_fonts}-${has_font_typography}-${has_color_scheme}" RUSTFLAGS="$link_cfg" \
    cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev \
        -p exact-core-link --bin exact-core-link -- \
        "$stage/assets/app.plan" "$stage/core-links.rs" $link_extra_flags
    export EXACT_CORE_LINKS="$stage/core-links.rs"
    rustflags="--cfg exact_core_product $rustflags"
else
    # Fail closed at build time (P13) if the plan uses constructs unadmitted by engine/core.
    link_extra_flags=""
    if [ "$has_images" = "1" ]; then
        link_extra_flags="$link_extra_flags --images"
    fi
    if [ "$has_tier2" = "1" ]; then
        link_extra_flags="$link_extra_flags --tier2"
    fi
    link_cfg="--cfg exact_native"
    if [ "$has_images" = "1" ]; then
        link_cfg="$link_cfg --cfg exact_typography --cfg exact_canvas_images"
    fi
    if [ "$has_native_views" = "1" ]; then
        link_cfg="$link_cfg --cfg exact_native_views"
    fi
    if [ "$has_fonts" = "1" ] || [ "$has_font_typography" = "1" ]; then
        link_cfg="$link_cfg --cfg exact_typography"
    fi
    if [ "$has_color_scheme" = "1" ]; then
        link_cfg="$link_cfg --cfg exact_scene_admission"
    fi
    if [ "$has_tier2" = "1" ]; then
        link_cfg="$link_cfg --cfg exact_tier2_text --cfg exact_typography"
    fi
    # shellcheck disable=SC2086
    CARGO_TARGET_DIR="$root/target/android/core-link-${has_images}-${has_native_views}-${has_tier2}-${has_fonts}-${has_font_typography}-${has_color_scheme}" RUSTFLAGS="$link_cfg" \
    cargo run --quiet --manifest-path "$root/Cargo.toml" --profile host-dev \
        -p exact-core-link --bin exact-core-link -- \
        "$stage/assets/app.plan" "$stage/core-links-check.rs" $link_extra_flags
fi
sysroot=$(rustc --print sysroot 2>/dev/null || true)
android_lock="$root/target/android/android-target-$pkg.lock"
if [ "$profile" = "web" ] && [ -n "$sysroot" ] && [ -d "$sysroot/lib/rustlib/src/rust/library/std" ]; then
    # Subshell prevents POSIX sh function-prefix assignments from leaking RUSTFLAGS into later cargo steps.
    (
        # shellcheck disable=SC2086
        export RUSTC_BOOTSTRAP=1 \
            CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$clang" \
            CC_aarch64_linux_android="$clang" \
            RUSTFLAGS="$rustflags -Zunstable-options -C panic=immediate-abort"
        run_locked_cdylib_build "$android_lock" "$stage/unstripped/libexact_android.so" \
            cargo build --manifest-path "$root/Cargo.toml" --profile "$profile" \
            --config "profile.${profile}.strip=false" -p exact-android $cargo_tier2_flags \
            --target aarch64-linux-android --message-format=json-render-diagnostics \
            -Z build-std=std,panic_abort
    )
else
    (
        # shellcheck disable=SC2086
        export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$clang" \
            CC_aarch64_linux_android="$clang" \
            RUSTFLAGS="$rustflags"
        run_locked_cdylib_build "$android_lock" "$stage/unstripped/libexact_android.so" \
            cargo build --manifest-path "$root/Cargo.toml" --profile "$profile" \
            --config "profile.${profile}.strip=false" -p exact-android $cargo_tier2_flags \
            --target aarch64-linux-android --message-format=json-render-diagnostics
    )
fi
if [ -x "$strip_bin" ]; then
    "$strip_bin" --strip-all -o "$stage/lib/arm64-v8a/libexact_android.so" "$stage/unstripped/libexact_android.so"
else
    cp "$stage/unstripped/libexact_android.so" "$stage/lib/arm64-v8a/libexact_android.so"
fi

if [ -n "$world_game" ]; then
    echo "[2b/6] Baking Vulkan shaders and building per-app libexact_surface.so for world=$world_game ($world_crate)..."
    printf '%s' "$world_game" > "$stage/assets/world.name"
    if [ -z "${EXACT_SPIRV_VAL:-}" ] && command -v bun >/dev/null 2>&1; then
        eval "$(bun "$root/gpu/scripts/vulkan-environment.mjs")"
    fi
    case "$world_crate" in
        exact-game-plant-life)
            cargo run --offline --manifest-path "$root/game/Cargo.toml" \
                -p exact-game-plant-life --example bake_shaders -- \
                --bake-assets "$stage/assets/$world_game.assets"
            cargo run --offline --manifest-path "$root/game/Cargo.toml" \
                -p exact-game-plant-life --example bake_shaders -- \
                --contract vulkan "$stage/assets/$world_game.shaders" \
                --meta "$stage/bake.meta" --assets "$stage/assets/$world_game.assets"
            ;;
        exact-game-vector-swarm)
            cargo run --offline --manifest-path "$root/game/Cargo.toml" \
                -p exact-game-vector-swarm --example bake_shaders -- \
                --contract vulkan "$stage/assets/$world_game.shaders" \
                --meta "$stage/bake.meta"
            ;;
        chronobounce)
            cargo run --offline --manifest-path "$root/game/Cargo.toml" \
                -p chronobounce --example bake_shaders -- \
                --contract vulkan "$stage/assets/$world_game.shaders" \
                --meta "$stage/bake.meta"
            ;;
        exact-game-drift|exact-game-greybox)
            cargo run --offline --manifest-path "$root/game/Cargo.toml" \
                -p exact-game-android --example bake_shaders -- \
                --game "$world_game" --out "$stage/assets/$world_game.shaders" --meta "$stage/bake.meta"
            ;;
        *)
            echo "Android Vulkan shader baker is not registered for world crate $world_crate (rules/DEFERRED.md)" >&2
            exit 2
            ;;
    esac
    bake_renderer=$(awk -F= '$1=="renderer"{print $2}' "$stage/bake.meta")
    bundle_sha=$(awk -F= '$1=="bundle_sha256"{print $2}' "$stage/bake.meta")
    manifest_sha=$(awk -F= '$1=="manifest_sha256"{print $2}' "$stage/bake.meta")
    if [ "$bake_renderer" != "baked" ] || [ -z "$bundle_sha" ] || [ -z "$manifest_sha" ]; then
        echo "shader bake metadata $stage/bake.meta did not produce a valid baked bundle pin" >&2
        cat "$stage/bake.meta" >&2 || true
        exit 1
    fi
    export EXACT_VULKAN_BUNDLE_SHA256="$bundle_sha"
    export EXACT_VULKAN_MANIFEST_SHA256="$manifest_sha"
    world_lock="$root/target/android/world-target-$pkg.lock"
    (
        export CARGO_TARGET_DIR="$root/target/android/world-target-$pkg"
        export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$clang"
        export CC_aarch64_linux_android="$clang"
        export RUSTFLAGS="--cfg exact_baked_shaders -C link-arg=-Wl,-z,max-page-size=16384"
        run_locked_cdylib_build "$world_lock" "$stage/unstripped/libexact_surface.so" \
            cargo build --offline --manifest-path "$stage/world-table/Cargo.toml" \
            --release --target aarch64-linux-android \
            --message-format=json-render-diagnostics \
            --config "$root/toolchain/device/release.toml" \
            --config 'profile.release.overflow-checks=true' \
            --config 'profile.release.panic="unwind"'
    )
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
    if [ "$has_images" = "1" ] && [ "$base" = "ImageStoreStub.kt" ]; then
        continue
    fi
    if [ "$has_tier2" = "1" ] && [ "$base" = "Tier2HostStub.kt" ]; then
        continue
    fi
    if [ "$has_tier2" != "1" ] && [ "$base" = "Tier2Shaper.kt" ]; then
        continue
    fi
    if [ "$has_clock" = "1" ] && [ "$base" = "DeadlineWakeStub.kt" ]; then
        continue
    fi
    if [ "$has_video" = "1" ] && [ "$base" = "ExactVideoHostStub.kt" ]; then
        continue
    fi
    if [ "$has_fonts" = "1" ] && [ "$base" = "ExactFontRegistryStub.kt" ]; then
        continue
    fi
    if [ "$has_dialogs" = "1" ] && [ "$base" = "ExactDialogHostStub.kt" ]; then
        continue
    fi
    if [ "$has_native_views" = "1" ] && [ "$base" = "ExactNativeViewHostStub.kt" ]; then
        continue
    fi
    kt_sources="$kt_sources $f"
done
if [ "$has_clock" = "1" ]; then
    kt_sources="$kt_sources $root/android/hybrid/app/src/main/java/exact/android/clock/DeadlineWake.kt"
fi
if [ "$has_video" = "1" ]; then
    kt_sources="$kt_sources $root/android/hybrid/app/src/main/java/exact/android/video/ExactVideoHost.kt"
fi
if [ "$has_dialogs" = "1" ]; then
    kt_sources="$kt_sources $root/android/hybrid/app/src/main/java/exact/android/dialogs/ExactDialogHost.kt"
fi
native_view_argfile=""
if [ "$has_native_views" = "1" ]; then
    kt_sources="$kt_sources $root/android/hybrid/app/src/main/java/exact/android/native_views/ExactNativeViewHost.kt"
    if [ -L "$app_dir/modules" ] || [ ! -d "$app_dir/modules/android" ] || [ -L "$app_dir/modules/android" ]; then
        echo "error: plan uses Kind::NativeView but $app_dir/modules/android is missing or a symlink" >&2
        exit 1
    fi
    native_view_argfile="$stage/native-views.args"
    # Confine app-owned modules/android/Exact*.kt files to the app directory without parsing
    # Kotlin; kotlinc directly resolves and type-checks the required explicit top-level
    # `package exact.android` factory `fun createExactModule(context: ExactModuleContext): ExactModule`
    # (matching Apple's explicit `let exactModule: ExactModule.Type` contract, P11/P13).
    python3 - "$app_dir" "$app_dir/modules/android" "$native_view_argfile" <<'PYEOF'
import os, sys

app_dir, mod_dir, arg_file = sys.argv[1], sys.argv[2], sys.argv[3]
real_app = os.path.realpath(app_dir)
real_root = os.path.realpath(mod_dir)
if not real_root.startswith(real_app + os.sep):
    raise SystemExit(f"refusing Android native module directory outside {real_app}: {mod_dir}")
files = []
for name in sorted(os.listdir(mod_dir)):
    if not (name.startswith("Exact") and name.endswith(".kt")):
        continue
    path = os.path.join(mod_dir, name)
    if "\n" in path or "\r" in path:
        raise SystemExit(f"refusing Android native module path with newline: {path!r}")
    if os.path.islink(path):
        raise SystemExit(f"refusing symlinked Android native module file: {path}")
    if not os.path.isfile(path):
        continue
    real_path = os.path.realpath(path)
    if not real_path.startswith(real_root + os.sep):
        raise SystemExit(f"refusing Android native module file outside {real_root}: {path}")
    files.append(path)
if not files:
    raise SystemExit(f"plan uses Kind::NativeView but no Exact*.kt files exist in {mod_dir}")
with open(arg_file, "w", encoding="utf-8") as af:
    for path in files:
        escaped = path.replace("\\", "\\\\").replace('"', '\\"')
        af.write(f'"{escaped}"\n')
PYEOF
fi
if [ "$has_fonts" = "1" ]; then
    kt_sources="$kt_sources $root/android/hybrid/app/src/main/java/exact/android/fonts/ExactFontRegistry.kt"
fi
if [ "$has_images" = "1" ]; then
    kt_sources="$kt_sources $root/android/hybrid/app/src/main/java/exact/android/symbols/ExactSymbolRenderer.kt"
    for imf in "$root"/android/hybrid/app/src/main/java/exact/android/images/*.kt; do
        kt_sources="$kt_sources $imf"
    done
fi
if [ "$has_tier2" = "1" ]; then
    for tf in "$root"/android/hybrid/app/src/main/java/exact/android/tier2/*.kt; do
        kt_sources="$kt_sources $tf"
    done
fi
if [ -n "$world_game" ]; then
    javac -source 17 -target 17 -cp "$android_jar" -d "$stage/classes" \
        "$root/android/shell/java/dev/exact/shell/ExactWorldSurface.java" \
        "$root/android/shell/java/dev/exact/shell/ExactWorldGlyphs.java"
    kt_sources="$kt_sources $root/android/hybrid/app/src/main/java/exact/android/world/ExactWorldHost.kt"
fi
compile_cp="$android_jar:$kotlin_stdlib:$stage/classes"
if [ -n "$kotlin_compiler_jar" ]; then
    # shellcheck disable=SC2086
    set -- $kt_sources
    if [ -n "$native_view_argfile" ]; then
        set -- "$@" "@$native_view_argfile"
    fi
    java -cp "$kotlin_compiler_cp" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler \
        -jvm-target 17 \
        -no-stdlib \
        -no-reflect \
        -classpath "$compile_cp" \
        -d "$stage/classes" \
        "$@"
else
    # shellcheck disable=SC2086
    set -- $kt_sources
    if [ -n "$native_view_argfile" ]; then
        set -- "$@" "@$native_view_argfile"
    fi
    "$kotlinc" \
        -jvm-target 17 \
        -no-reflect \
        -classpath "$compile_cp" \
        -d "$stage/classes" \
        "$@"
fi

echo "[4/6] Packaging DEX & APK..."
(cd "$stage/classes" && zip -q -r "$stage/app-classes.jar" .)
if [ -f "$r8_jar" ]; then
    java -cp "$r8_jar" com.android.tools.r8.R8 \
        --release \
        --min-api "$api_level" \
        --lib "$android_jar" \
        --pg-conf "$root/android/hybrid/app/proguard-rules.pro" \
        --output "$stage/dex" \
        "$stage/app-classes.jar" \
        "$kotlin_stdlib"
else
    "$build_tools/d8" \
        --release \
        --min-api "$api_level" \
        --lib "$android_jar" \
        --output "$stage/dex" \
        "$stage/app-classes.jar" \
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

if { [ "$has_images" = "1" ] || [ "$has_video" = "1" ] || [ "$has_fonts" = "1" ]; } && [ -d "$app_dir/assets" ] && [ ! -L "$app_dir/assets" ]; then
    python3 - "$app_dir/assets" "$stage/assets/app_assets" "$has_images" "$has_video" "$has_fonts" <<'PYEOF'
import os, shutil, sys
src_root, dst_root, has_images, has_video, has_fonts = sys.argv[1], sys.argv[2], sys.argv[3] == "1", sys.argv[4] == "1", sys.argv[5] == "1"
ALLOWED_EXT = set()
if has_images:
    ALLOWED_EXT.update({".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".heic", ".heif"})
if has_video:
    ALLOWED_EXT.update({".mp4", ".m4v"})
if has_fonts:
    ALLOWED_EXT.update({".ttf", ".otf"})
for dirpath, dirnames, filenames in os.walk(src_root, followlinks=False):
    dirnames[:] = sorted(d for d in dirnames if not d.startswith(".") and not os.path.islink(os.path.join(dirpath, d)))
    for fn in sorted(filenames):
        if fn.startswith("."):
            continue
        full = os.path.join(dirpath, fn)
        if os.path.islink(full) or not os.path.isfile(full):
            continue
        if os.path.splitext(fn)[1].lower() not in ALLOWED_EXT:
            continue
        if has_video and os.path.splitext(fn)[1].lower() in {".mp4", ".m4v"} and os.path.splitext(fn)[1] not in {".mp4", ".m4v", ".MP4", ".M4V"}:
            raise SystemExit(f"bundled video `{fn}` must use lowercase `.mp4`/`.m4v` extension")
        if has_fonts and os.path.splitext(fn)[1].lower() in {".ttf", ".otf"} and os.path.splitext(fn)[1] not in {".ttf", ".otf", ".TTF", ".OTF"}:
            raise SystemExit(f"bundled font `{fn}` must use `.ttf`/`.otf` extension (no mixed case)")
        rel = os.path.relpath(full, src_root)
        dest = os.path.join(dst_root, rel)
        os.makedirs(os.path.dirname(dest), exist_ok=True)
        shutil.copyfile(full, dest)
PYEOF
fi

"$build_tools/aapt2" link \
    -I "$android_jar" \
    --manifest "$stage/AndroidManifest.xml" \
    -A "$stage/assets" \
    -0 .plan \
    -0 .shaders \
    -0 .assets \
    -0 .name \
    -0 .exls \
    -0 .json \
    -0 .mp4 \
    -0 .m4v \
    -0 .MP4 \
    -0 .M4V \
    -0 .ttf \
    -0 .otf \
    -0 .TTF \
    -0 .OTF \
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
