#!/usr/bin/env bash
# Reproduce the register, value and page experiment from the repository root.
set -euo pipefail
root=$PWD
work=${CORE_TRIAL_WORK:-$root/target/explore}
reader=$root/js/bench/reading/core_trial.py
base=4019c5fb551e9145c85e77eacc650d03c4711bb4
base_src=$root/target/core-base
first_src=$root/target/core-first
masked_src=$root/target/core-masked
export CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=8 CARGO_NET_OFFLINE=true HERMES_LEAN_SYS_OFFLINE=1
export BENCH_CPU=${BENCH_CPU:-72}
mkdir -p "$work"

build_space() {
    df -h "$root" >&2
    (( $(df -B1 --output=avail "$root" | tail -1) >= 20 * 1024**3 ))
}
features() {
    case "$1" in
        checked) opts=() ;;
        guard) opts=(--features exact-js-vm/guard-registers) ;;
        masked) opts=(--features exact-js-vm/masked-registers) ;;
        unchecked) opts=(--features exact-js-vm/unchecked-core) ;;
        direct) opts=(--features exact-js-vm/direct-pages) ;;
        tagged) opts=(--features exact-js-vm/tagged-numbers) ;;
        *) return 1 ;;
    esac
}
trial() { python3 "$reader" "$work" "$@"; }
case "${1:-}" in
prepare)
    prepared=${CORE_TRIAL_PREPARED:?directory prepared by the LLP 1189 reading}
    mkdir -p "$base_src" "$first_src" "$masked_src"
    git archive "$base" | tar -x -C "$base_src"
    git archive 76fbead79 | tar -x -C "$first_src"
    git archive 23278d190 | tar -x -C "$masked_src"
    # replay and counts may have compiled a different reader from these paths.
    for tree in "$base_src" "$first_src" "$masked_src"; do touch "$tree/js/bench/src/reading.rs"; done
    build_space
    cargo build --locked --release --manifest-path "$base_src/Cargo.toml" --target-dir "$root/target" \
        -p exact-js-bench --bin exact-js-bench -p exact-js-test262 --bin test262-rust-vm
    cp target/release/exact-js-bench "$work/main"
    cp target/release/test262-rust-vm "$work/test262-main"
    (cd "$work" && ./main generate)
    cp "$prepared/g1-hermes" "$work/"
    for job in j4 j5; do
        cp "$prepared/input/$job".{mjs,hbc,js,hermes.js} "$work/input/"
        (cd "$work" && ./main compile "$job")
    done
    (cd "$work" && sha256sum --check "$root/js/bench/reading/core-evidence/forms.sha256")
    for path in "$work"/input/m-*.js; do
        cat "$path" >"${path%.js}.mjs"
        echo 'export { main };' >>"${path%.js}.mjs"
    done
    for mode in checked guard unchecked direct tagged masked; do
        features "$mode"
        manifest=$first_src/Cargo.toml
        if [[ $mode == masked ]]; then manifest=$masked_src/Cargo.toml; fi
        build_space
        cargo build --manifest-path "$manifest" --target-dir "$root/target" --locked --release -p exact-js-bench --bin exact-js-bench \
            -p exact-js-test262 --bin test262-rust-vm "${opts[@]}"
        cp target/release/exact-js-bench "$work/$mode-final"
        cp target/release/test262-rust-vm "$work/$mode-final-262"
    done
    ;;
library)
    trial --runners main checked-final guard-final unchecked-final direct-final tagged-final g1-hermes --jobs j4 j5
    ;;
masked)
    trial --runners main checked-final masked-final unchecked-final direct-final g1-hermes --jobs j4 j5
    ;;
pairs)
    trial --runners checked-final unchecked-final --samples 33 --jobs j4 j5
    ;;
number-pairs)
    trial --runners checked-final tagged-final --samples 33 --jobs j4 j5
    ;;
page-pairs)
    trial --runners unchecked-final direct-final --samples 22 --jobs j4 j5
    ;;
kernels)
    trial --runners main checked-final guard-final unchecked-final direct-final --jobs m-loop \
        m-call-closure{0,1,3,8} m-call-method m-read-shape{1,3} m-write-shape{1,3}
    ;;
masked-kernels)
    trial --runners main checked-final masked-final unchecked-final --jobs m-loop \
        m-call-closure1 m-read-shape1 m-write-shape1
    ;;
hermes-profile)
    (cd "$work"
     for job in j4 j5; do
         for sample in {0..7}; do
             taskset -c "$BENCH_CPU" env LD_PRELOAD="$TMPDIR/js-g1/sample.so" \
                 G1_SAMPLE_OUT="$work/$job.hermes.leaf-$sample" ./g1-hermes "$job" 10 bytecode .hbc
         done
     done
     python3 "$TMPDIR/js-g1/symbols.py" j{4,5}.hermes.leaf-{0..7})
    ;;
extra)
    trial --runners main checked-final direct-final --jobs m-loop m-call-{bound,native,getter,new,generator-next,apply,spread,argument-count} \
        m-read-symbol m-store-computed-key m-instanceof
    ;;
counts)
    # The only native change to this base reader prints the fuel delta.
    cp js/bench/src/reading.rs "$base_src/js/bench/src/reading.rs"
    for mode in main checked guard unchecked direct tagged masked; do
        opts=()
        manifest=$first_src/Cargo.toml
        if [[ $mode == masked ]]; then manifest=$masked_src/Cargo.toml; fi
        if [[ $mode == main ]]; then manifest=$base_src/Cargo.toml; else features "$mode"; fi
        build_space
        cargo build --release --locked --target-dir "$root/target/counts" --config profile.release.debug-assertions=true \
            --manifest-path "$manifest" -p exact-js-bench --bin exact-js-bench "${opts[@]}"
        cp "$root/target/counts/release/exact-js-bench" "$work/count-$mode"
        for job in j4 j5; do
            (cd "$work" && "./count-$mode" counts "$job") >"$work/$job.$mode.counts"
        done
    done
    ;;
kernel-counts)
    mkdir -p "$work/kernel-counts"
    for mode in main checked unchecked direct masked; do
        for job in $("$work/main" micro-list); do
            case "$job" in alloc-*) continue;; esac
            (cd "$work" && "./count-$mode" counts "m-$job") >"$work/kernel-counts/$job.$mode.counts"
        done
    done
    ;;
fresh-counts)
    # Count new logical records, including reused free handles. Ordinary
    # allocation counters also include replacement payloads for live handles.
    for revision in "$base" 76fbead79 23278d190; do
        tree="$root/target/core-fresh-$revision"
        mkdir -p "$tree"
        git archive "$revision" | tar -x -C "$tree"
        file="$tree/js/vm/src/heap.rs"
        test "$(rg -Fc 'row.0 + 1, row.1 + payload.len() as u64' "$file")" -eq 1
        sed -i 's/row.0 + 1, row.1 + payload.len() as u64/row.0 + u64::from(old.is_none()), row.1 + payload.len() as u64/' "$file"
        cp js/bench/src/reading.rs "$tree/js/bench/src/reading.rs"
        case "$revision" in
            "$base") modes=(main) ;;
            76fbead79) modes=(checked guard unchecked direct tagged) ;;
            23278d190) modes=(masked) ;;
        esac
        for mode in "${modes[@]}"; do
            opts=()
            if [[ $mode != main ]]; then features "$mode"; fi
            build_space
            cargo build --release --locked --target-dir "$root/target/fresh-counts" --config profile.release.debug-assertions=true \
                --manifest-path "$tree/Cargo.toml" -p exact-js-bench --bin exact-js-bench "${opts[@]}"
            for job in j4 j5; do
                (cd "$work" && "$root/target/fresh-counts/release/exact-js-bench" counts "$job") >"$work/$job.$mode.new-records"
            done
        done
    done
    ;;
replay)
    # Give each VM the same native replay reader.
    for tree in "$base_src" "$first_src" "$masked_src"; do cp js/bench/src/reading.rs "$tree/js/bench/src/reading.rs"; done
    for mode in main checked guard unchecked direct tagged masked; do
        opts=()
        manifest=$first_src/Cargo.toml
        if [[ $mode == masked ]]; then manifest=$masked_src/Cargo.toml; fi
        if [[ $mode == main ]]; then manifest=$base_src/Cargo.toml; else features "$mode"; fi
        build_space
        cargo build --release --locked --manifest-path "$manifest" --target-dir "$root/target" -p exact-js-bench --bin exact-js-bench "${opts[@]}"
        (cd "$work" && for job in j4 j5; do "$root/target/release/exact-js-bench" warm-fuel "$job"; done) >"$work/native.$mode.fuel"
    done
    ;;
test262)
    for images in 0 1; do
        if (( images )); then export EXACT_TEST262_IMAGES=1; else unset EXACT_TEST262_IMAGES; fi
        "$work/test262-main" run --jobs 4 --records "$work/main.$images.262" >"$work/main.$images.log"
        for mode in checked guard unchecked direct tagged masked; do
            "$work/$mode-final-262" run --jobs 4 --records "$work/$mode.$images.262" >"$work/$mode.$images.log"
            cmp "$work/main.$images.262" "$work/$mode.$images.262"
        done
    done
    ;;
wasm)
    export CORE_TRIAL_INPUT=$work/input
    export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS='-C link-arg=-zstack-size=67108864'
    for mode in checked guard direct masked; do
        features "$mode"
        build_space
        cargo build --release --locked --target wasm32-unknown-unknown -p exact-js-bench --example core_word_replay "${opts[@]}"
        node -e 'WebAssembly.instantiate(require("fs").readFileSync(process.argv[1]), {env:{mark_call(){}}}).then(({instance})=>{
          for (const job of [4,5]) console.log(job,String(instance.exports.warm_fuel(job)))})' \
            target/wasm32-unknown-unknown/release/examples/core_word_replay.wasm
    done
    ;;
wasm-prepare)
    export CORE_TRIAL_INPUT=$work/input
    export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS='-C link-arg=-zstack-size=67108864'
    for revision in "$base" 76fbead79 23278d190; do
        tree="$root/target/core-wasm-$revision"
        mkdir -p "$tree"
        git archive "$revision" | tar -x -C "$tree"
        mkdir -p "$tree/js/bench/examples"
        cp js/bench/src/{main,reading}.rs "$tree/js/bench/src/"
        cp js/bench/examples/core_word_replay.rs "$tree/js/bench/examples/"
        case "$revision" in
            "$base") modes=(main) ;;
            76fbead79) modes=(checked guard unchecked direct) ;;
            23278d190) modes=(masked) ;;
        esac
        for mode in "${modes[@]}"; do
            opts=()
            runner=main
            if [[ $mode != main ]]; then features "$mode"; runner=$mode-final; fi
            build_space
            cargo build --release --locked --manifest-path "$tree/Cargo.toml" --target-dir "$root/target/wasm-clock" \
                --target wasm32-unknown-unknown -p exact-js-bench --example core_word_replay "${opts[@]}"
            cp "$root/target/wasm-clock/wasm32-unknown-unknown/release/examples/core_word_replay.wasm" "$work/$runner.wasm"
        done
    done
    ;;
wasm-library)
    trial --wasm --runners main checked-final masked-final unchecked-final direct-final g1-hermes --jobs j4 j5
    ;;
layout)
    echo 'target,mode,value_bytes,object_id_bytes,pointer_bytes,handle_row_bytes,location_bytes,cache_slot_bytes,cache_site_bytes,frame_bytes'
    for revision in "$base" 76fbead79; do
        tree="$root/target/core-layout-$revision"
        mkdir -p "$tree"
        git archive "$revision" | tar -x -C "$tree"
        cat >>"$tree/js/vm/src/ic.rs" <<'RS'
pub fn trial_layout() -> [usize; 8] {
    use std::mem::size_of;
    [size_of::<crate::JsValue>(), size_of::<u32>(), size_of::<usize>(),
     size_of::<Option<crate::heap::Entry>>(), size_of::<crate::heap::Location>(),
     size_of::<Slot>(), size_of::<Site>(), size_of::<crate::Frame>()]
}
RS
        echo 'pub use ic::trial_layout;' >>"$tree/js/vm/src/lib.rs"
        mkdir -p "$tree/js/vm/examples"
        cat >"$tree/js/vm/examples/trial_layout.rs" <<'RS'
fn main() { println!("{:?}", exact_js_vm::trial_layout()); }
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn width(i: usize) -> usize { exact_js_vm::trial_layout()[i] }
RS
        if [[ $revision == "$base" ]]; then modes=(main); else modes=(checked direct); fi
        for mode in "${modes[@]}"; do
            opts=()
            if [[ $mode != main ]]; then features "$mode"; fi
            for arch in x86_64-unknown-linux-gnu wasm32-unknown-unknown; do
                build_space
                cargo build --release --locked --manifest-path "$tree/Cargo.toml" --target-dir "$root/target/layout" \
                    --target "$arch" -p exact-js-vm --example trial_layout "${opts[@]}"
                bin="$root/target/layout/$arch/release/examples/trial_layout"
                if [[ $arch == wasm* ]]; then
                    widths=$(node -e 'const i=new WebAssembly.Instance(new WebAssembly.Module(require("fs").readFileSync(process.argv[1]))); console.log(Array.from({length:8},(_,n)=>i.exports.width(n)).join(","))' "$bin.wasm")
                else
                    widths=$("$bin" | tr -d '[] ')
                fi
                echo "$arch,$mode,$widths"
            done
        done
    done
    ;;
*) echo 'usage: core_trial.sh prepare|library|masked|pairs|number-pairs|page-pairs|kernels|masked-kernels|extra|counts|kernel-counts|fresh-counts|replay|test262|wasm|wasm-prepare|wasm-library|hermes-profile|layout' >&2; exit 2 ;;
esac
