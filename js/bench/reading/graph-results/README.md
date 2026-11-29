# Reproducing the load-time graph reading

Run from the repository root on Linux x86-64. The measurements used one logical CPU of an AMD EPYC 9454, Linux 6.8.0-149, Rust 1.97.0 (LLVM 22.1.6), Node 24.13.1, Bun 1.4.2 and the benchmark's pinned HBC 99 interpreter. All durations in the raw CSVs are milliseconds. The primary series clocks the eleventh checked call with a monotonic wall clock. Each runner starts in a fresh process, evaluates its module and checks ten warmups before timing. Engine order rotates for each sample. A micro job executes a million iterations, so its milliseconds are also nanoseconds per iteration.

## Inputs and builds

Use the offline environment supplied for the reading, including `BENCH_CPU=70`, `CARGO_INCREMENTAL=0`, `CARGO_BUILD_JOBS=8`, `CARGO_NET_OFFLINE=true`, `HERMES_LEAN_SYS_OFFLINE=1`, `EXACT_TEST262_DIR` and the pinned Bun on PATH. The commands assume Bash. In a reconstruction, keep all builds inside the worktree's own target directory. The following shell function checks space before a build.

```sh
s=$PWD/target/explore
w=$s/work
r=$PWD/js/bench/reading
mkdir -p "$w"
disk() { df -h /var/cache/expose-build && test "$(df --output=avail -BG /var/cache/expose-build | tail -1 | tr -cd '0-9')" -ge 20; }
```

The benchmark executable is built with `disk && cargo build --release --locked -p exact-js-bench --bin exact-js-bench`. Copy `target/release/exact-js-bench` to the path in the first column at the indicated revision. Keep the normal release settings for timed runners. The symbolized builds add `--config profile.release.strip=false`. The primary graph and the final formatted build have identical native benchmark text sections (SHA-256 `ce720bc736a2f7020dad4018c6b25f94c3f069bb2646fdc852b5cad787349296`).

| Local runner under `$s` | Revision | Executable |
|---|---|---|
| main, main-sym | 4019c5fb5 | Packed dispatch, normal and symbolized |
| scalar | 927287dff | One handler per packed word |
| chain | 01a7b361b | Fused packed handlers |
| decoded | b95e2df28 | Fused decoded operands |
| fused, graph | 8dd9b45e1 | Bounded direct links and guarded helper calls, normal and symbolized |
| musttail | a4e82b9ec | Explicit sibling calls, built with `RUSTC_BOOTSTRAP=exact_js_vm` and symbols |
| graph-profile | report head | Symbolized release with `--config 'profile.release.debug="line-tables-only"'` |

For the portable reader and CPU measurements, build the report head's `js/bench/examples/graph_cost.rs` and `js/bench/src/setup.rs` against each VM. For example, from a clean report head, the commands below recreate the main probe while keeping the measurement code identical. Run them in the indicated order. Repeating with the report head gives the graph probe. The historical musttail VM requires the environment flag in the table. Capture the output at each revision before rebuilding the next.

```sh
git restore --source=4019c5fb5 -- js/vm
disk && cargo build --locked --release -p exact-js-bench --example graph_cost
cp target/release/examples/graph_cost "$s/main-probe"
disk && cargo build --locked --release -p exact-js-bench --example graph_cost --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/examples/graph_cost.wasm "$s/main.wasm"
git restore --source=HEAD -- js/vm
```

Use the same report example when rebuilding all wasm modules. Use `RUSTFLAGS='-C target-feature=+tail-call'` for the extra `main-tc.wasm`, `graph-tc.wasm` and `musttail.wasm` builds. The two default modules need ordinary wasm32. Build `main-count` and `graph-count` from each VM revision with its matching `js/bench/src/reading.rs`, using `--target-dir target/js-counts --config profile.release.debug-assertions=true` on the benchmark build command. For the unchanged conformance runner use `disk && cargo build --locked --release -p exact-js-test262 --bin test262-rust-vm` against each VM and retain the executable as `main262` or `graph262`.

Follow the [input preparation instructions](../../README.md) through the frozen-lockfile Bun install, then run `disk && python3 "$r/prepare.py" "$w"` with the release benchmark in place. This builds the pinned baseline adapters, generates the micro fixtures and wraps every engine's copy of the same body. The reading only needs its Exact and Hermes outputs. The J4 and J5 body SHA-256 values are `d9b546357bb4fbb52dbe7fdcc133ddf00604c30d5baf65bac36b2c4d23b6679e` and `9dff5f3e43ea014db4dfaf522de127c48457519c56f97953dcd0016056128d4c`. Generate bytecode for the wasm micro jobs and the two synthetic inputs once.

```sh
(cd "$w" && for j in m-loop m-call-closure1 m-read-shape1; do ../main compile "$j"; done)
"$s/graph-probe" --pads "$w/input"
```

## Readings

Each output path must be new. The reader preserves each sample, the zero-based within-round position and the checked fuel difference where the runner provides it. For the native throughput series Exact compiles from the file form before the timer and Hermes loads its separately compiled optimized bytecode. The CPU and wasm probes read separate compilations of the same Exact bytecode.

```sh
o=$s/repeat
mkdir -p "$o"
jobs=$(rg '^(call-|read-|write-|store-|instanceof$)' "$w/input/micro.list" | sed 's/^/m-/')
python3 "$r/graph.py" "$w" "$o/native.csv" "$s/main" "$s/fused" "$w/g1-hermes" --jobs j4 j5 m-loop $jobs
python3 "$r/graph.py" "$w" "$o/layout.csv" "$s/main" "$s/scalar" "$s/chain" "$s/decoded" "$w/g1-hermes" --jobs m-loop j4 j5
python3 "$r/graph.py" "$w" "$o/cpu.csv" "$s/main-probe" "$s/graph-probe" --cpu --jobs j4 j5 pad-0 pad-128
python3 "$r/graph.py" "$w" "$o/verify.csv" "$s/main-probe" "$s/graph-probe" --verify --jobs j4 j5
python3 "$r/graph.py" "$w" "$o/restore.csv" "$s/main-probe" "$s/graph-probe" --restore --jobs j4 j5
python3 "$r/graph.py" "$w" "$o/tail-native.csv" "$s/fused" "$s/musttail" --jobs m-loop j4 j5
python3 "$r/graph.py" "$w" "$o/wasm.csv" "$s/main.wasm" "$s/graph.wasm" "$s/musttail.wasm" --jobs m-loop pad-0 pad-128 m-call-closure1 m-read-shape1 j4 j5
python3 "$r/graph.py" "$w" "$o/tail-wasm.csv" "$s/main.wasm" "$s/main-tc.wasm" "$s/graph.wasm" "$s/graph-tc.wasm" "$s/musttail.wasm" --jobs m-loop
```

The CPU reader measures Linux per-thread scheduled running time around the checked call. Verification is the average of 100 verify-and-drop operations on a loaded file buffer. Restore times one decode and reconstruction of the checkpoint immediately after package initialization and checks the first call. Neither includes the filesystem read. The pad jobs run 100,000 iterations with 0 or 128 extra unconditionally successful CheckFuel words. Subtract their medians and divide by 12.8 for ns per added word, including span overhead. Kernel net times subtract each engine's own median bare loop from its median gross job. Absolute values and paired ratios retain different information on a loaded core.

## Counts, images and qualification

```sh
for j in j4 j5; do
    expected=49995000
    if [ "$j" = j5 ]; then expected=10000; fi
    for v in main graph; do
        (cd "$w" && taskset -c "$BENCH_CPU" "../$v-count" counts "$j") >"$o/$v-$j.counts"
        taskset -c "$BENCH_CPU" "$s/$v-probe" "$w/input/$j.exbc" --replay "$expected" >"$o/$v-$j.replay"
    done
    cmp "$o/main-$j.replay" "$o/graph-$j.replay"
    taskset -c "$BENCH_CPU" "$s/hermes-count" "$w/input/$j.hbc" "$expected" >"$o/hermes-$j.counts"
done
for v in main graph; do
    "$s/${v}262" run --jobs 4 --records "$o/$v.tsv"
    EXACT_TEST262_IMAGES=1 "$s/${v}262" run --jobs 4 --records "$o/$v-images.tsv"
done
cmp "$o/main.tsv" "$o/graph.tsv"
cmp "$o/main-images.tsv" "$o/graph-images.tsv"
disk && cargo test --release --locked -p exact-js-vm -p exact-js-bench --no-fail-fast
disk && cargo test --release --locked --target-dir target/js-counts --config profile.release.debug-assertions=true -p exact-js-vm -p exact-js-bench --no-fail-fast
```

The corpus revision was `4db99ac4dc8924279ae07ed3246385924e878519`. The Test262 record digest for both modes on both VMs was `96010177c22d572efa8ef14bd718331d3146c846638a09617a7b974032ebf4a0`. Each TSV records the path, status and diagnostic. The statuses were 1,178 passed, 36,887 passed-strict, 9,890 failed, 3,169 unsupported, 691 refused and 499 trapped. The `fuel_cuts_a_fused_run` test rejected skipping the first fused transfer, and `a_jump_to_a_linked_call` rejected bypassing the actual callee check. The release build also needs a type annotation for an existing heap-cap test's iterator sum.

Each row of counters.csv gives the whole eleventh call. Divide by 10,000 to obtain the per-record or per-step rate. Exact allocations count heap records. Exact calls sum mutually exclusive callee kinds and omit the overlapping route counters. Hermes sums explicit call/construct opcodes including CallBuiltin. Its allocation count and bytes come from the Hades cell constructor notification. The separately instrumented Hermes executable only supplies counts. The timing executable uses the stock pinned release bundle.

Build that counting executable without editing the supplied Hermes source. The shell variable `compiler` is the absolute path reported as `HERMES_LEAN_HERMESC_PATH` by the verified bundle.

```sh
src=$TMPDIR/hermes-src
build=$PWD/target/graph-hermes-counts
compiler=$(sed -n 's/^cargo:rustc-env=HERMES_LEAN_HERMESC_PATH=//p' target/g1-hermes-bundle/debug/build/hermes-lean-sys-*/output | sort -u)
disk && cmake -S "$src" -B "$build" -G Ninja -DCMAKE_BUILD_TYPE=Release -DHERMESVM_PROFILER_OPCODE=ON -DHERMES_MEMORY_INSTRUMENTATION=ON -DHERMES_ENABLE_INTL=OFF -DHERMES_ENABLE_DEBUGGER=OFF -DHERMES_ENABLE_TEST_SUITE=OFF -DHERMES_ENABLE_TOOLS=OFF
mkdir -p "$build/bin"
cp "$compiler" "$build/bin/hermesc"
disk && cmake --build "$build" --target hermesvm_a jsi boost_context -j8
disk && c++ -std=c++20 -O3 -DNDEBUG -I "$src/API" -I "$src/API/jsi" -I "$src/public" -I "$src/include" "$r/graph-hermes-counts.cc" -Wl,--wrap=_ZN6hermes2vm6GCBase8newAllocEPKNS0_6GCCellEj -Wl,--start-group "$build/lib/libhermesvm_a.a" "$build/jsi/libjsi.a" "$build/external/boost/boost_1_86_0/libs/context/libboost_context.a" -Wl,--end-group -licui18n -licuuc -licudata -ltinfo -ldl -pthread -lm -o "$s/hermes-count"
```

## CPU sampling

The supplied signal sampler interrupts the thread every 1.003 ms of CPU time and records its executing PC. The symbolizer expands each PC into inline locations. For baseline-profile.csv use the top symbol in the baseline stack. For profile.csv group the final graph at its first VM source location. Categories include any semantic work LLVM inlines there. The whole process includes bytecode verification, module initialization and 33 checked calls. The sampling measurements are separate from the eleven timing observations.

```sh
for j in j4 j5; do
    (cd "$w" && taskset -c "$BENCH_CPU" env LD_PRELOAD="$TMPDIR/js-g1/sample.so" G1_SAMPLE_OUT="$o/final-$j.pc" ../graph-profile "$j" 10 3 bytecode)
done
python3 "$r/graph-profile.py" "$TMPDIR/js-g1/symbols.py" "$o"/final-*.pc >"$o/profile.csv"
```

For the baseline samples use `main-sym` in place of `graph-profile` and include `m-loop`. The baseline symbolized build has function names without line tables. The top dispatch function accounted for 20.4% of J4, 17.6% of J5 and 84.1% of the bare loop. These include work inlined into dispatch. Sampling a fused handler likewise counts its arithmetic, checks and argument accesses.

## Representation and compilation

The linker selects among 32 sequence specializations using the suffix of tags at each PC. The selection was informed by these workloads. Node sizes are `size_of::<Node>()` for the five 32-bit payloads, function pointer, two byte fields and two-byte span. There is one node per original instruction and no heap box per closure. J4 has 58,482 instructions across 824 functions and J5 has 104,286 across 1,735. The old packed layout spills 1,585 and 3,789 instructions respectively. The reported memory is live instruction storage, excluding vector capacity, constants, shared input bytes, the temporary tag vector used when linking and other function metadata.

The x86-64 text section measured by `size -A` grows 35,984 bytes. To inspect a handler, use `nm -nSC "$s/graph"`, then `objdump -d --start-address=ADDRESS --stop-address=END "$s/graph"` over the function's address and length. Both native variants have 70 scalar or fused handler symbols, 68 with an indirect jump. Constant opcode matches fold inside each specialization. The continuation retains its run-time function-pointer load. On wasm, `llvm-objdump -d "$s/graph.wasm" | rg -c 'call_indirect'` counts indirect calls. Search `return_call_indirect` separately on the tail-call modules. These counts cover the entire executable probe.

The VM source files touched by the measured revision totaled 5,300 lines before and 5,741 after, including the existing capacity test. The node graph replaced the packed-word representation and the dispatch loop in place.

## Branch continuations

The stable graph hands a taken or fallthrough branch to the span driver with the same borrowed frame. Two further trials transfer directly from the branch handler to the successor handler. Each carries the remaining fuel and the coordinates of the last entered block so a failed guard identifies its original PC. `direct32` at `749e09dd5` bounds the chain at 32 original instructions across branches. `directtail` at `d21108bc5` removes the chain limit and requires explicit sibling calls. Its native build uses `RUSTC_BOOTSTRAP=exact_js_vm`, and its wasm build also needs `RUSTFLAGS='-C target-feature=+tail-call'`. Build both as for the corresponding primary benchmark and wasm probe. Disabling the branch transfer failed the backedge credit test at its expected nine crossed instructions.

```sh
python3 "$r/graph.py" "$w" "$o/direct-native.csv" "$s/main" "$s/fused" "$s/direct32" "$s/directtail" "$w/g1-hermes" --jobs m-loop m-call-closure1 m-read-shape1 j4 j5
python3 "$r/graph.py" "$w" "$o/direct-wasm.csv" "$s/graph.wasm" "$s/direct32.wasm" "$s/directtail.wasm" --jobs m-loop j4 j5
```

Both direct branch variants matched all Test262 file records in ordinary and image modes, passed both release suites with and without development counters and matched the package replay observations. The scalar, packed-fusion, decoded and bounded explicit-tail trials passed their release suites and ordinary Test262 comparison. Their image comparison was outside the intermediate qualification. Each tested revision and mode is in qualification.csv.

## Kernels and memory

The 13 call kinds and seven property operations each have 11 samples on all three engines. In kernels.csv, `gross_ns` includes the loop, `net_ns` subtracts each runner's own bare-loop median and the four count columns subtract the same bare-loop workload. The bare-loop row gives its absolute values. Repeat the counts command above with `m-$kind`, giving the Hermes counter `input/m-$kind.hbc` and the number in `input/m-$kind.answer`. The numerator in each count column is divided by one million. Counts use instrumented processes, independent of the timing series. All corpus and kernel timings use the stock Hermes executable.

The linked executable sizes in sizes.csv are from the six existing release size probes on each VM. Each probe checked its expected answer. The core-only executable grew from 1,547,056 to 1,587,048 bytes. The graph passed both Linux allocator admission tests, which take their process baselines after bytecode verification. The shared decoded program is an additional allocation.

```sh
disk && cargo build --locked --release -p exact-js-bench --bins
for p in core_only core_plus_typed core_plus_optional intl_core_probe intl_en_probe intl_gb_probe; do
    "target/release/$p" && wc -c "target/release/$p" && size -A "target/release/$p"
done
disk && cargo test --locked --release -p exact-js-conformance --test real_memory --test sparse_pages --no-fail-fast -- --nocapture --test-threads=1
```

## CPU-time repeat

The first CPU-time series used the probe at `1c9767052` and overlapped a separate disassembly process which exited on signal 9. The largest J5 graph observation was 3,212 ms. The complete original series is in cpu.csv. The repeat uses the probe at `f2a3125d0` for both VMs, yields before reading per-thread scheduling counters, and also records monotonic elapsed time for the same checked call. The two additional executables are built as `main-probe` and `graph-probe`, and copied to `main-clock` and `graph-clock`. Compile each with its respective VM.

```sh
python3 "$r/graph.py" "$w" "$o/cpu-repeat.csv" "$s/main-clock" "$s/graph-clock" --cpu --jobs j4 j5 pad-0 pad-128
```

For a reference CPU profile, use the stock executable after the timing runs. Each process produces 110 checked calls including its ten warmups. Group the top symbol in each sample as for baseline-profile.csv.

```sh
for j in j4 j5; do
    (cd "$w" && taskset -c "$BENCH_CPU" env LD_PRELOAD="$TMPDIR/js-g1/sample.so" G1_SAMPLE_OUT="$o/reference-$j.pc" ./g1-hermes "$j" 10 bytecode .hbc 100)
done
python3 "$TMPDIR/js-g1/symbols.py" "$o/reference-j4.pc" "$o/reference-j5.pc"
```

The stock interpreter's largest leaf symbol was `Interpreter::interpretFunction`, at 42.0% of 3,133 J4 samples and 61.5% of 3,143 J5 samples. Computed property descriptor lookup accounted for 7.6% and 7.1%. This release bundle provides symbol-level attribution. The VM graph profile has source-level inline attribution.

With direct branch links on both sides, the paired unbounded/bounded ratios for the bare loop, J4 and J5 were 0.811, 1.003 and 1.008 on x86-64, and 0.686, 1.005 and 0.984 on wasm32. The unbounded case combines mandatory tail transfers with removal of the 32-word bound. With the bound kept and just the transfer made mandatory, the two independent wasm bare-loop series gave paired ratios of 0.940 and 1.090. The package pairs were 1.001 and 1.000.

`medians.csv` gives each series' median and observed range and the median and range of within-round time ratios to the first listed runner. Every timing series has eleven checked observations in every cell and a rotating first engine. Package fuel in every instrumented timing observation matched the eleventh-turn difference in replay.csv. In the CPU repeat, J4 CPU medians were 701.11 and 681.99 ms and J5 medians were 972.93 and 958.39 ms. The paired ratios were 0.946 and 1.017. Both primary and repeat observations are retained.
