#!/bin/sh
set -eu
if [ "$#" -ne 2 ]; then
  echo "usage: android/build.sh <app.contract> <output-directory>" >&2
  exit 2
fi
repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
app=$1
out=$2
target=${EXACT_ANDROID_TARGET_DIR:-"$out/cargo"}
mkdir -p "$out/plan" "$out/jni/arm64-v8a" "$target"
PATH="$HOME/.cargo/bin:$PATH"
export PATH
export ANDROID_HOME=${ANDROID_HOME:-/home/ccheever/Android/Sdk}
export ANDROID_SDK_ROOT=${ANDROID_SDK_ROOT:-"$ANDROID_HOME"}
CARGO_BUILD_JOBS=2 cargo run -j2 --manifest-path "$repo/Cargo.toml" -p contract -- build "$app" -o "$out/plan/app.plan"
ndk=${ANDROID_NDK_HOME:-"$ANDROID_HOME/ndk/29.0.14206865"}
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android31-clang"
CARGO_TARGET_DIR="$target" cargo build -j2 --manifest-path "$repo/Cargo.toml" --profile host-dev --target aarch64-linux-android -p exact-android
cp "$target/aarch64-linux-android/host-dev/libexact_android.so" "$out/jni/arm64-v8a/"
"$repo/android/gradlew" --no-daemon --max-workers=2 -p "$repo/android" :app:assembleDebug -PexactPlanDir="$out/plan" -PexactJniDir="$out/jni"
cp "$repo/android/app/build/outputs/apk/debug/app-debug.apk" "$out/exact.apk"
