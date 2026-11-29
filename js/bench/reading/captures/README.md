# Reproduce the capture experiment

Use the release profile and environment in the reading guide, with `BENCH_CPU=68`, the
64 MiB heap and eight build jobs. Check free space with `df -h /var/cache/expose-build`
before each build. At least 20 GB must be free. Commands below run from the worktree root.
`W` is an absolute prepared reading directory, with `input/` and the standard Hermes adapter.
Keep the recipe in `D` available at both revisions, for example by copying this directory
to `target/recipe`. All build outputs live below this worktree's `target/`.

The measurement used the prepared inputs in `$TMPDIR/rwjs19b/r2`. Rebundling J4 and J5
with the current frozen lockfile gave identical bytes. Their body SHA-256 digests are
`d9b546357bb4fbb52dbe7fdcc133ddf00604c30d5baf65bac36b2c4d23b6679e` and
`9dff5f3e43ea014db4dfaf522de127c48457519c56f97953dcd0016056128d4c`.
The corresponding HBC digests are `b691a9b3244a90066d79dd857015be949e603c9df6691bfebd3c43aafb1b03df`
and `04566445266682eff2b30b51df907a6261ab5dd29b4c98885d48db7258a8953f`.

## Runners

At `4019c5fb5` use `label=main`. At `e333e44dc` use `label=cells`. The first command
leaves symbols in the release binary. The instruction stream uses the workspace release
settings in both runs.

```sh
cargo build --release --locked --config 'profile.release.strip=false' -p exact-js-bench --bin exact-js-bench
cp target/release/exact-js-bench "$W/$label"
bash "$D/train.sh" "$W" "target/train-$label"
cp "target/train-$label/use/release/exact-js-bench" "$W/trained-$label"
cargo build --release --locked --config profile.release.debug-assertions=true --target-dir target/counts -p exact-js-bench --bin exact-js-bench
counted="$PWD/target/counts/release/exact-js-bench"
for j in j4 j5; do (cd "$W" && "$counted" counts "$j") >"$W/${label/cells/lazy}-counts-$j.csv"; done
```

For a new reading directory, the parent bench guide's `prepare.py` writes the
training modules and expected answers alongside J4 and J5. Keep a copy of `g1-first`
in the directory for the standard harness. The three-engine rotation uses `g1-hermes`.
Choose a new output CSV filename for each run.

The training set contains J1 with four shapes, J6 and five checked million-operation
microbenchmarks. Each process runs one call after loading its module. The separate
in-sample control uses seven calls apiece of J4 and J5, including each process's module
setup in its training profile.

```sh
gen="$PWD/target/train-cells/generate/release/exact-js-bench"
mkdir "$W/target-training"
for j in j4 j5; do (cd "$W" && LLVM_PROFILE_FILE="$W/target-training/%m.profraw" "$gen" "$j" 6); done
tools="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin"
"$tools/llvm-profdata" merge "$W/target-training" -o "$W/targeted.profdata"
RUSTFLAGS="-Cprofile-use=$W/targeted.profdata" cargo build --release --locked --target-dir target/pgo-targeted --config 'profile.release.strip=false' -p exact-js-bench --bin exact-js-bench
cp target/pgo-targeted/release/exact-js-bench "$W/target-trained-cells"
python3 "$D/compare.py" "$W" "$W/primary.csv" "$W/main" "$W/trained-cells"
python3 "$D/compare.py" "$W" "$W/rotation.csv" "$W/main" "$W/cells" "$W/trained-main" "$W/trained-cells" "$W/target-trained-cells"
```

Measure the linked code section with
`size -A "$W/main" "$W/trained-cells"` and read the two `.text` rows.

The two standard-harness readings use
`python3 js/bench/reading/measure.py "$W" "$W/$candidate" "$W/read-$candidate" j4 j5 --before "$W/main" "$W"`
with `candidate=cells` and `candidate=trained-cells`. Each timing file retains every
warm sample. A sample includes checking the answer. The ten warm-ups and module
evaluation precede the clock. LLVM code generation and all profiling happen outside
the timed processes.

## Where the work goes

`events.csv` divides each observed count by 10,000. The Exact allocation rows use the
heap record kind number from `js/vm/src/value.rs`. They count both newly allocated
identities and payloads replaced on an existing identity. Source coverage separates
those cases. Exact's first five call counters classify callees. Getter and native
callback rows overlap them. Core built-in invocations have their own coverage row.
The raw opcode census reports wide words as `op255` and resolves their operations in
the `general` rows. The wide words on J4 and J5 are calls with a receiver.

Hermes counts opcodes by subtracting its own histograms immediately before and after
the checked eleventh call. Link wrapping counts the memory-instrumented collector's
new-cell hook, including paired allocations. Source coverage records direct bytecode
calls, calls through the callable entry, native and bound entries, generator resumes,
tag extraction and pointer decoding. Routes overlap. Hermes directly untags some
pointers and decodes compressed pointers elsewhere. Its object references require
zero lookups in an Exact-style stable handle table.

```sh
bash "$D/hermes.sh" coverage "$W"
for j in j4 j5; do (cd "$W" && ./g1-hermes "$j" 10 bytecode .hbc 1 stats) >"$W/hermes-stats-$j.csv"; done
bash "$D/rust-counts.sh" "$W" "$W/main" "$W/cells"
```

The Rust source census subtracts nine-warm-up process totals from ten-warm-up totals
with identical bytecode and a final checked call in each. LLVM reported coverage
mismatches for the core registry identity function and, on J5, an array-index helper.
The selected record-publication and instruction totals independently match the VM's
own counters exactly. Tag-test counts are source-level operations. Native code can
fold them together or eliminate a bounds check.

`cpu.csv` attributes CPU-time samples to the first identifiable VM operation in the
inlined stack. Collection includes its descendants. Each sample has one owner.
Shared property routines include both reads and writes. Dispatch includes unresolved
inlined handlers. Some optimized bounds checks share a source address with the
load. Estimated microseconds per record or step are the release median in milliseconds
times the sample fraction divided by ten. This normalizes separately instrumented
builds. It does not isolate the cost of removing a single check.

Use Hermes source `d412d3bd851278712c20cca25d094e32641a0465`. The CPU sampler
uses the main thread's CPU clock because this host restricts hardware perf events.
It uses a 1.003 ms interval and a 16-entry frame-pointer
walk. The first quarter of each run is discarded to exclude startup. Concurrent
collector wall time can extend beyond samples attributed to the main thread. The
pre-existing host helpers `$TMPDIR/js-g1/sample.c` and `symbols.py` have SHA-256
`a56a1cadaefc6af27ff0dca6d5832f0b5e4e4706740b6a89d4e20bbf2f7306d1` and
`667a2d4bdbcd92efbbc9e74768e6bd7cc889c2ebae5590f6a1a99466d07b6522`.

Build the baseline symbolized runner at its revision with
`RUSTFLAGS=-Cforce-frame-pointers=yes cargo build --release --locked --target-dir target/symbols --config 'profile.release.strip=false' --config 'profile.release.debug="line-tables-only"' -p exact-js-bench --bin exact-js-bench`.
Compile J4 and J5 with `(cd "$W" && ./main compile "$j")` and run
`bash "$D/sample.sh" "$W" main target/symbols/release/exact-js-bench 4019c5fb5`.
Repeat the build at the capture revision with
`RUSTFLAGS="-Cforce-frame-pointers=yes -Cprofile-use=$PWD/target/train-cells/trained.profdata"`,
then run `bash "$D/sample.sh" "$W" pgo target/symbols/release/exact-js-bench e333e44dc`.

```sh
bash "$D/hermes.sh" symbols "$W"
bash "$D/sample.sh" "$W" hermes "$W/hermes-symbols" d412d3bd8
python3 "$D/evidence.py" "$W" "$W/results"
```

To refresh just the CPU table from existing symbolized samples, use
`python3 "$D/evidence.py" --cpu-only "$W" "$W/results"` after running the classifier.

## Checking the readings

The retained three-engine rotation is in [primary.csv](results/primary.csv).
The six-engine rotation and the two independent standard-harness readings retain
individual samples in [rotation.csv](results/rotation.csv) and [replications.csv](results/replications.csv).
Elapsed ratios in the report pair engines by workload and sample number, then take
the median of the eleven ratios. Absolute times are separate medians of eleven times.
The [event census](results/events.csv) records operations per workload unit. The
[CPU census](results/cpu.csv) retains the sample count and percentage in each group.

Prepare the release suites and the two per-file Test262 readings at each revision.
Use the test binary from the profile-use build for the trained variant. Compare the
per-file records for the same mode with `cmp`.

```sh
cargo test --release --locked -p exact-js-compile -p exact-js-vm -p exact-js-vm-api -p exact-js-bench
cargo build --release --locked -p exact-js-test262 --bin test262-rust-vm
target/release/test262-rust-vm run --jobs 8 --records "$W/$label.records"
EXACT_TEST262_IMAGES=1 target/release/test262-rust-vm run --jobs 8 --records "$W/$label-image.records"
```

Run the SDK ledger after preparing the bundles in the conformance guide.
The wasm reader writes all rows before reporting the tracked ledger differences.
The prototype gives the same rows on x86-64 and wasm32.

```sh
S2_BUNDLES="$W/pinned-sdk" cargo run --release --locked -p exact-js-conformance --example sdk_replay -- --record >"$W/native-replay.tsv"
S2_BUNDLES="$W/pinned-sdk" RUSTFLAGS='-C link-arg=-zstack-size=67108864' cargo build --release --locked -p exact-js-conformance --example sdk_replay --target wasm32-unknown-unknown
node js/conformance/examples/sdk-replay.mjs target/wasm32-unknown-unknown/release/examples/sdk_replay.wasm >"$W/wasm-replay.tsv"
cmp "$W/native-replay.tsv" "$W/wasm-replay.tsv"
diff -u js/conformance/examples/sdk-replay.tsv "$W/native-replay.tsv"
```
