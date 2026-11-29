#!/usr/bin/env bash
# Count source operations in the eleventh call, subtracting two deterministic
# processes on the same bytecode after nine and ten untimed warm-ups.
set -euo pipefail
work=$(realpath "$1")
main=$(realpath "$2")
candidate=$(realpath "$3")
root=$PWD
bin="$root/target/rust-coverage/release/exact-js-bench"
tools="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin"
df -h /var/cache/expose-build
test "$(df --output=avail -B1 /var/cache/expose-build | tail -1)" -ge 20000000000
LLVM_PROFILE_FILE="$work/rust-coverage-build-%m.profraw" RUSTFLAGS=-Cinstrument-coverage \
    cargo build --release --locked --config 'profile.release.strip=false' --target-dir target/rust-coverage -p exact-js-bench --bin exact-js-bench
for engine in main cells; do
    compiler=$candidate
    if [[ "$engine" == main ]]; then compiler=$main; fi
    dir="$work/cov-$engine"
    mkdir -p "$dir/input"
    cp "$work/input/"{j4,j5}.mjs "$dir/input/"
    (
        cd "$dir"
        for job in j4 j5; do
            "$compiler" compile "$job"
            for warm in 9 10; do
                LLVM_PROFILE_FILE="$job-$warm.profraw" taskset -c "${COUNT_CPU:-$BENCH_CPU}" "$bin" "$job" "$warm" 1 bytecode
                "$tools/llvm-profdata" merge -sparse "$job-$warm.profraw" -o "$job-$warm.profdata"
                "$tools/llvm-cov" export -instr-profile="$job-$warm.profdata" "$bin" \
                    "$root/js/vm/src/heap.rs" "$root/js/vm/src/value.rs" "$root/js/vm/src/lib.rs" \
                    "$root/js/vm/src/vm.rs" >"$job-$warm.json"
            done
        done
    )
done
