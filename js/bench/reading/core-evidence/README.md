# Register and page access trial

Run from the repository root on Linux x86-64. The baseline is `4019c5fb5`; the first five measured VM configurations are `76fbead79`. The masked register file is `23278d190`. Rust 1.97.0, LLVM 22.1.6, AMD EPYC 9454, logical CPU 72 (SMT sibling 24). The workspace release profile uses thin LTO. All the timing reads below check the answer on every warm-up and on the measured call.

## Inputs and commands

Set the environment in the exploration brief. `CORE_TRIAL_PREPARED` names a directory made by the standard benchmark preparation, holding the pinned baseline adapter, body manifest and HBC files. The pinned HBC version is 99. The records in this directory used `$TMPDIR/rwjs19b/r2`. The seven native timing executables reproduced byte for byte on the reading host. Their digests are in [runners.sha256](runners.sha256). The source and HBC digests are in [forms.sha256](forms.sha256). The first command builds the base from a local archive, generates the kernel bodies, and builds each experimental executable.

```sh
export CORE_TRIAL_PREPARED="$TMPDIR/rwjs19b/r2" BENCH_CPU=72
r=js/bench/reading/core_trial.sh
bash "$r" prepare
bash "$r" library >target/explore/final-library.csv
bash "$r" masked >target/explore/masked-library.csv
bash "$r" pairs >target/explore/safety-pairs.csv
bash "$r" kernels >target/explore/kernels.csv
bash "$r" extra >target/explore/kernels-extra.csv
bash "$r" counts
bash "$r" kernel-counts
bash "$r" replay
bash "$r" wasm
bash "$r" test262
```

The first library series retains its [raw measurements](library.csv), [medians](library-medians.csv) and [within-round comparisons](library-comparisons.csv). The second library series includes the masked file and retains its [raw times](masked-library.csv), [medians](masked-medians.csv) and [paired comparisons](masked-comparisons.csv). The initial kernels have [raw times](kernels.csv) and [loop-subtracted times](kernel-medians.csv). The [qualification record](qualification.csv) lists both Test262 comparisons, the release suites and the wasm replays.

Each time sample is the eleventh checked call of a fresh process. Exact starts the clock after compile, load, initialization and ten warm-ups. Hermes loads the HBC from the same body. The harness rotates process order every round and reverses workload order on alternate rounds. Process CPU and wall columns include initialization and all eleven calls. The main measurement is the warm clock inside each process. Kernel jobs run a million operations, so the numeric millisecond total equals ns per iteration including the loop. Subtract the same build’s `m-loop` median from the same series for the incremental kernel time. A ratio greater than one means more elapsed time. Summarize any timing CSV with `python3 js/bench/reading/core_trial_stats.py timings FILE`.

## Load-independent counts

[The counters](counts.csv) describe the eleventh checked call. Divide by 10,000 for a record or step. Exact counts bytecode dispatches, including one per fused reduction, reached callees grouped by kind, heap-record puts including rewrites, handle-table probes, page-table probes and schedule-7 fuel. An accessor or native-to-JS call is counted once by callee kind. Exact allocation bytes are record payloads. Hermes counts issued Call or Construct bytecodes including builtin calls, and newly allocated GC cells including internal backing storage. A builtin can invoke further JS functions internally. Hermes has no equivalent of Exact’s handle/page tables. Its allocation bytes are the GC’s own total including headers. Bytecodes and heap records have engine-specific meanings.

The count-only Hermes runner uses its unmodified source at `d412d3bd851278712c20cca25d094e32641a0465`, matching the pinned binary. Its opcode profiler provides before/after histograms. Its memory instrumentation calls `GCBase::newAlloc` for every new cell on the mutator, including both halves of a pair. The static link counts that hook. The timed runs use the pinned release adapter. The total allocated bytes were independently read from the timed build’s own statistics.

```sh
h="$TMPDIR/hermes-src"
b=target/hermes-counts
df -h /var/cache/expose-build
cmake -S "$h" -B "$b" -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_COMPILER=clang -DCMAKE_CXX_COMPILER=clang++ \
  -DHERMESVM_PROFILER_OPCODE=ON -DHERMES_MEMORY_INSTRUMENTATION=ON -DHERMES_ENABLE_TEST_SUITE=OFF \
  -DHERMES_BUILD_LEAN_LIBHERMES=ON -DHERMES_ENABLE_DEBUGGER=OFF -DHERMES_ENABLE_INTL=ON -DHERMES_ALLOW_BOOST_CONTEXT=0
cmake --build "$b" --target hermesvm -j8
clang++ -std=c++20 -O2 -DHERMES -DCORE_TRIAL_HERMES_COUNTS -I "$h/API" -I "$h/API/jsi" -I "$h/public" -I "$b/include" \
  js/bench/reading/native.cc -Wl,--wrap=_ZN6hermes2vm6GCBase8newAllocEPKNS0_6GCCellEj \
  -Wl,--start-group "$b/lib/libhermesvm_a.a" "$b/jsi/libjsi.a" -Wl,--end-group -licui18n -licuuc -licudata -ltinfo -ldl -pthread -lm \
  -o target/explore/hermes-counters
(cd target/explore && for j in j4 j5; do ./hermes-counters "$j" 10 bytecode .hbc 1 stats >"$j.hermes.counts"; done)
python3 js/bench/reading/core_trial_stats.py counts target/explore
```

## CPU samples

[Exclusive leaf counts and percentages](profiles.csv) cover initialization and the eleven calls from bytecode. The 1.003 ms thread CPU sampler and ELF symbolizer were supplied with the baseline reading under `$TMPDIR/js-g1`. An inlined operation is attributed to its containing symbol. The “other” category includes initialization, builtins, string handling and unidentified libc instructions. The symbol matching rules are in `core_trial_stats.py`.

Build `exact-js-bench` with the same release options as in `prepare` plus `--config profile.release.strip=false`. Save the baseline executable as `target/explore/main-symbols`, the default build as `checked-symbols` and the `exact-js-vm/direct-pages` build as `direct-symbols`. The input bytecode files come from `prepare`.

```sh
(cd target/explore && for j in j4 j5; do for m in main checked direct; do
  taskset -c "$BENCH_CPU" env LD_PRELOAD="$TMPDIR/js-g1/sample.so" G1_SAMPLE_OUT="$PWD/$j.$m.residual" "./$m-symbols" "$j" 10 1 bytecode
done; done && python3 "$TMPDIR/js-g1/symbols.py" *.residual)
python3 js/bench/reading/core_trial_stats.py profiles target/explore
```

## Correctness and compatibility

Run `cargo test --release --locked --no-fail-fast -p exact-js-vm -p exact-js-bench` for the default and for each of `--features exact-js-vm/guard-registers`, `exact-js-vm/masked-registers`, `exact-js-vm/unchecked-core`, `exact-js-vm/direct-pages`, `exact-js-vm/tagged-numbers`. Test262 file records include the status and the failure reason. Both native runs, ordinary and checkpoint-at-turn-boundaries, compare the complete files using `cmp`. The pinned corpus is `4db99ac4`. Both baseline record files have SHA-256 `96010177c22d572efa8ef14bd718331d3146c846638a09617a7b974032ebf4a0`.

```sh
export XDG_CACHE_HOME="$PWD/target/miri-cache" MIRI_SYSROOT="$PWD/target/miri-sysroot"
df -h /var/cache/expose-build
cargo +nightly miri setup
cargo +nightly miri test --locked --target-dir target/miri --manifest-path js/vm/Cargo.toml --lib --features direct-pages core_trial_
cargo test --release --locked -p exact-js-conformance --test checkpoints --features exact-js-vm/direct-pages
cargo test --release --locked -p exact-js-conformance --test checkpoints --features exact-js-vm/tagged-numbers
```

The unboxed schedule-5 continuation returns the recorded answers, fuel and charge. Its next encoded image hashes to `baeddb51…` where the older writer produced `6624da95…`. The original integer-tag control passes the digest assertion. The compressed-handle lookup must validate record kind and identity in every configuration. The direct-page address never appears in the image.

The 4,096-word tail tripped `seeded_an_excess_that_does_not_repeat_is_cleared` in the supplementary conformance fuel sweep. On five isolated repeats the small fixture took 9.6–11.8 µs and the large fixture 111.6–117.5 µs. The test flags growth greater than fourfold to at least 100 µs without corresponding fuel. Both the checked slice and the direct page build passed all five repeats. The masked variant instead initializes a power-of-two backing, exposing only the live prefix to GC and suspend. To reproduce the fork test, run `cargo test --release --locked -p exact-js-conformance --features exact-js-vm/guard-registers --test fuel_sweep seeded_an_excess_that_does_not_repeat_is_cleared`.

The matched access series compares checked and unchecked register and page extents in immediately adjacent fresh processes over 33 rounds. The addresses, numeric representation, call path and inline caches are identical in that pair. File order rotates and workload order alternates as in the eleven-round series. Grouped medians and paired ratios can diverge on this shared CPU.

The supplementary conformance groups were `frames`, `snapshots`, `sparse_pages`, `images_at_the_cap`, `real_memory` and the default `fuel_sweep` tests. Checked, masked and direct passed all groups. Padded passed every group apart from the fork timing probe. The three hourly/filtered fuel sweeps remained ignored. Arm64 and wasm Test262 were unmeasured.

The masked file passed the isolated fork check in five of five repeats. The 14 touched VM Rust source paths total 7,249 lines at the base and 8,092 with the six configurations and their tests. On the scalar expression used for a masked read, Rust 1.97 on x86-64 emits a file-nonempty test followed by add, decrement, AND and load. Release disassembly of the complete dispatcher includes indirect jump tables. Its symbol occupies 12,675 bytes at the base, 14,927 with checked slices and 14,343 with direct pages.

The [kernel counters](kernel-counts.csv) give whole-call totals for one million iterations of each bare loop, call and property body. The five builds matched on instructions, calls, allocation puts and fuel for all 21 kernels. Run `bash js/bench/reading/core_trial.sh kernel-counts` after `counts`, then `python3 js/bench/reading/core_trial_stats.py kernel-counts target/explore`. The pre-change J4 and J5 profiles had 5,605 and 10,605 CPU ticks. Dispatch held 1,154 and 1,802, and resolving a heap row to its bytes held 429 and 1,096.

The `replay` command prints the difference in cumulative fuel across the eleventh call in an uninstrumented release build of each VM. It loads the base compiler’s shared bytecode and checks all eleven answers. All seven native configurations report J4 37,000,846 and J5 69,285,224. The [qualification table](qualification.csv) also gives the wasm fuel totals.

For a timing CSV, `python3 js/bench/reading/core_trial_stats.py comparisons FILE` divides times within each round. The percentage of the original gap closed by a change is the median of 100 × (reference − variant) / (main − Hermes) over those rounds. The median interval uses binomial order statistics at coverage of at least 95%, conditional on independent pairs. Host activity can correlate successive rounds.

[Work by opcode, callee, allocation kind and counter](work-by-kind.csv) comes from the same counted calls. Checked access cut attribute probes per record from 233 to 120 and per step from 290 to 221. Shape walks stayed at 97 and 76. J5 still copies 63 suspended register words out and 63 back per step. The first-word cache or raw address changes physical lookup work within those bytecodes.

Miri’s small configuration runs one generated program at each of eleven register widths and 80 page operations. The release fuzz cases run 32 programs per width and 8,000 page operations. The Stacked Borrows checks and the combined `MIRIFLAGS=-Zmiri-tree-borrows` run admitted all three tests.
