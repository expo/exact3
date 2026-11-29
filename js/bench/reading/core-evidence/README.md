# Register and page access trial

Run from the repository root on Linux x86-64. The baseline is `4019c5fb5`, the first five VM configurations are `76fbead79`, and the masked register file is `23278d190`. The host ran Rust 1.97.0 and LLVM 22.1.6 on an AMD EPYC 9454. Timings used logical CPU 72 (SMT sibling 24). The workspace release profile uses thin LTO. All the timing reads below check the answer on every warm-up and on the measured call.

## Inputs and commands

Set the environment in the exploration brief. `CORE_TRIAL_PREPARED` names a directory made by the standard benchmark preparation, holding the pinned baseline adapter, body manifest and HBC files. The pinned HBC version is 99. The records in this directory used `$TMPDIR/rwjs19b/r2`. The seven native timing executables reproduced byte for byte on the reading host. Their digests are in [runners.sha256](runners.sha256). The source and HBC digests are in [forms.sha256](forms.sha256). The first command builds the base from a local archive, generates the kernel bodies, and builds each experimental executable.

```sh
export CORE_TRIAL_PREPARED="$TMPDIR/rwjs19b/r2" BENCH_CPU=72
r=js/bench/reading/core_trial.sh
bash "$r" prepare
bash "$r" library >target/explore/final-library.csv
bash "$r" masked >target/explore/masked-library.csv
bash "$r" pairs >target/explore/safety-pairs.csv
bash "$r" number-pairs >target/explore/number-pairs.csv
bash "$r" page-pairs >target/explore/page-pairs.csv
bash "$r" kernels >target/explore/kernels.csv
bash "$r" extra >target/explore/kernels-extra.csv
bash "$r" masked-kernels >target/explore/masked-kernels.csv
bash "$r" counts
bash "$r" kernel-counts
bash "$r" fresh-counts
bash "$r" layout >target/explore/layout.csv
bash "$r" replay
bash "$r" wasm
bash "$r" wasm-prepare
bash "$r" wasm-library >target/explore/wasm-library.csv
bash "$r" test262
bash "$r" hermes-profile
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

The [33-pair measurements](safety-pairs.csv) and [paired ratios](safety-comparisons.csv) compare checked and unchecked register and page extents in immediately adjacent fresh processes over 33 rounds. The addresses, numeric representation, call path and inline caches are identical in that pair. File order rotates and workload order alternates as in the eleven-round series. Grouped medians and paired ratios can diverge on this shared CPU.

The supplementary conformance groups were `frames`, `snapshots`, `sparse_pages`, `images_at_the_cap`, `real_memory` and the default `fuel_sweep` tests. Checked, masked and direct passed all groups. Padded passed every group apart from the fork timing probe. The three hourly/filtered fuel sweeps remained ignored. The Test262 runs used native x86-64. ARM64 execution, wasm Test262 and the complete SDK replay were outside this reading.

The masked file passed the isolated fork check in five of five repeats. The 14 touched VM Rust source paths total 7,249 lines at the base and 8,092 with the six configurations and their tests. On the scalar expression used for a masked read, Rust 1.97 on x86-64 emits a file-nonempty test followed by add, decrement, AND and load. Release disassembly of the complete dispatcher includes indirect jump tables. Its symbol occupies 12,675 bytes at the base, 14,927 with checked slices and 14,343 with direct pages.

The [kernel counters](kernel-counts.csv) give whole-call totals for one million iterations of each bare loop, call and property body. The five builds matched on instructions, calls, allocation puts and fuel for all 21 kernels. Run `bash js/bench/reading/core_trial.sh kernel-counts` after `counts`, then `python3 js/bench/reading/core_trial_stats.py kernel-counts target/explore`. The [pre-change J4 and J5 profiles](baseline-profile.csv) had 5,605 and 10,605 CPU ticks. Dispatch held 1,154 and 1,802, and resolving a heap row to its bytes held 429 and 1,096.

The `replay` command prints the difference in cumulative fuel across the eleventh call in an uninstrumented release build of each VM. It loads the base compiler’s shared bytecode and checks all eleven answers. All seven native configurations report J4 37,000,846 and J5 69,285,224. The [qualification table](qualification.csv) also gives the wasm fuel totals.

For a timing CSV, `python3 js/bench/reading/core_trial_stats.py comparisons FILE` divides times within each round. The percentage of the original gap closed by a change is the median of 100 × (reference − variant) / (main − Hermes) over those rounds. The median interval uses binomial order statistics at coverage of at least 95%, conditional on independent pairs. Host activity can correlate successive rounds.

[Work by opcode, callee, allocation kind and counter](work-by-kind.csv) comes from the same counted calls. Checked access cut attribute probes per record from 233 to 120 and per step from 290 to 221. Shape walks stayed at 97 and 76. J5 still copies 63 suspended register words out and 63 back per step. The first-word cache or raw address changes physical lookup work within those bytecodes.

Miri’s small configuration runs one generated program at each of eleven register widths and 80 page operations. The release fuzz cases run 32 programs per width and 8,000 page operations. The Stacked Borrows checks and the combined `MIRIFLAGS=-Zmiri-tree-borrows` run admitted all three tests.

The cost of the tested safety rule uses the 33-pair proportional saving applied to checked time as a fraction of the original main–Hermes gap in each eleven-round series. That multiplier (median checked / (main − Hermes) within rounds) was 0.854 and 0.909 for J4, and 1.025 and 0.917 for J5. The resulting gap shares are 2.33–2.48% and 1.66–1.85%. Logical field-offset and handle-kind validation still execute in the unchecked core.

Splitting the 33 pairs by process order gives unchecked/checked ratios of 0.976 and 0.970 for J4, and 0.989 and 0.973 for J5 (unchecked first and second, respectively).

The [logical allocation counts](fresh-records.csv) distinguish new handles, including reuse of a free handle number, from replacement of the payload of a live handle. The count-only archive increments the existing counter when `old.is_none()` in `Heap::put`. Every native build produced 520,033 new records and 30,000 rewrites on J4, and 435,688 new records and 222,587 rewrites on J5. Run `fresh-counts` after `counts`, then `python3 js/bench/reading/core_trial_stats.py fresh-counts target/explore`.

The wasm clock uses Node 24.13.1. Each fresh instance receives a host import that reads the monotonic clock before and after the eleventh checked call. This benchmark-only integer callback has no access to guest memory. `wasm-prepare` builds the archived VMs and links the timing reader, and `wasm-library` uses the native Hermes adapter as its reference.

[Compiled type sizes](layout.csv) use stable Rust `size_of` in archived builds on both targets. The value stays eight bytes and the compressed id four. The native handle-table row stays 32 bytes. On wasm32 it grows from 20 bytes to 28 with the cached record word, or 24 with the four-byte page address. An inline cache site grows from a 32-byte vector-bearing header to 304 bytes on native and from 16 to 296 bytes on wasm32. Main also allocates backing slots for populated vectors. The trial holds all four slots directly in the site. The existing logical charge is 1,024 bytes per site in each build. Each of the six [wasm binaries](wasm-runners.sha256) checked both answers and both fuel totals in the timing reader.

The [extended kernels](kernels-extra.csv) and their [loop-subtracted medians](extra-medians.csv) complete the 21 bare-loop, call and property bodies. Each table subtracts the bare loop of that build in that series. Constructor calls fell from 1,343 ns on main to 1,175 ns checked and 1,086 ns with raw pages. Spread calls rose from 3,153 ns to 3,428 ns checked and 3,455 ns with raw pages.

The [Hermes leaf samples](hermes-profile.csv) aggregate eight fresh adapter processes for each workload. The interpreter loop accounted for 40.8% of J4's 2,946 samples and 57.9% of J5's 3,078. The named and computed descriptor routines together accounted for 16.2% on J4. The computed descriptor alone took 8.6% on J5. Run `hermes-profile`, then `python3 js/bench/reading/core_trial_stats.py hermes-profiles target/explore`.

A separate masked-file comparison covered [the bare loop and representative call, read and write](masked-kernels.csv). The [medians](masked-kernel-medians.csv) for checked / masked / unchecked were 81.6 / 81.1 / 72.5 ns for the loop. Above their own loops, the one-argument closure cost 79.6 / 129.5 / 74.6 ns, the single-shape named read 48.7 / 41.3 / 32.3 ns and the named write 106.4 / 119.0 / 118.3 ns. Including its loop, the masked closure was 1.268× checked in the median matched round.

The [numeric representation pairs](number-pairs.csv) compare identical checked cores using binary64 for every number or preserving the existing signed-integer tag. [Tagged/unboxed ratios](number-comparisons.csv) were 1.00233 on J4 and 1.00934 on J5. Tagged won 16 and 14 of 33 rounds. Both median intervals include 1. This isolates the representation change from caching, frame and pointer changes.

The [wasm timings](wasm-library.csv), [medians](wasm-medians.csv) and [within-round ratios](wasm-comparisons.csv) compare five wasm builds and the native Hermes adapter. Relative to wasm main, checked took 0.822× / 0.907× in paired J4 / J5 rounds. Unchecked/checked was 0.949 / 0.999. Its 98.8% intervals were 0.736–1.497 / 0.796–1.065. All runs include linear-memory access, the handle-kind checks, fuel debit and GC. Raw pages cost 1.039× / 1.029× the corresponding unchecked version retaining the first record word in those rounds.

The [22 adjacent page-layout pairs](page-pairs.csv) compare two unchecked VMs. One retains the record’s first word in the handle row and the other keeps the page address. [Raw/word elapsed](page-comparisons.csv) was 0.99556 / 0.96337, with 98.3% median intervals of 0.92308–1.04517 / 0.87776–1.03278. Raw won 12 / 14 of 22 rounds. The two broader native rotations had raw slower in the median paired round on each workload. The direction depends on the reading, while the reduction in page probes is deterministic.
