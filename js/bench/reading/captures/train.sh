#!/usr/bin/env bash
# Build the interpreter with a profile from seven checked, held-out training jobs.
# Run from the repository root, passing a prepared reading directory and a new
# directory below target for this training run.
set -euo pipefail
work=$(realpath "$1")
dest=$(realpath -m "$2")
case "$dest/" in "$PWD/target/"*) ;; *) exit 2;; esac
mkdir "$dest"
mkdir "$dest/raw" "$dest/build-profiles"
build() {
    df -h /var/cache/expose-build
    test "$(df --output=avail -B1 /var/cache/expose-build | tail -1)" -ge 20000000000
    cargo build --release --locked --config 'profile.release.strip=false' "$@"
}
RUSTFLAGS="-Cprofile-generate=$dest/build-profiles" build --target-dir "$dest/generate" -p exact-js-bench --bin exact-js-bench
(
    cd "$work"
    export LLVM_PROFILE_FILE="$dest/raw/%m.profraw"
    for job in j1-4 j6 m-call-method m-call-generator-next m-alloc-object4 m-alloc-closure m-store-computed-key; do
        "$dest/generate/release/exact-js-bench" "$job" 0
    done
)
profdata="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/llvm-profdata"
"$profdata" merge "$dest/raw" -o "$dest/trained.profdata"
RUSTFLAGS="-Cprofile-use=$dest/trained.profdata" build --target-dir "$dest/use" -p exact-js-bench --bin exact-js-bench -p exact-js-test262 --bin test262-rust-vm
