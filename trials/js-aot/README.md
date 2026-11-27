# Application JavaScript ahead of time

This trial measures fresh Linux processes through the first checked answer. It
uses the data module in `apps/web-fixture/data/app.ts`, the Bell and Tide modules
from the CLI fixtures, the station-departure conformance fixture, the three
pinned libraries and the workloads in [the benchmark protocol](../../js/bench/README.md).
The two asynchronous CLI fixtures have checked local replies, and the Tide
fixture also has an untimed loopback run through real fetch.

The checked-in [results](results.csv) contain 11 samples per successful group.
`launch_ms` starts with resident bytes before realm creation. `external_ms`
starts before process creation and includes reading the artifact and emitting the
checked result line. `open_ms` ends before the first export call. Exact's export
wrapper owns ordinary initialization, so its `open_ms` also ends before that
initialization. `warm_ms` is the complete eleventh checked call in one realm.
RSS uses the kernel high-water mark in KiB. The load columns contain the
one-minute load average at the timed calls. The full runner and all-in-one
embedded runner include the files used exclusively by the instrument.

The source control for the one-file fixtures is type-erased source with a small
export adapter. The controls with imports use Rolldown without tree shaking or
minification to create one linked closure. The bundled leg retains the same
entry and answer with tree shaking and minification enabled. Native runners
use strict scripts through the same host boundary in all rows. Exact uses its
module compiler. The Effect runner supplies ambient timer, console, URL and
text codec shapes. The exercised capabilities trap if actually invoked.

The host starts an independent realm per process. Source and bytecode work is
part of launch if it runs there. External file inputs use a warm filesystem cache
during the series. The embedded J8 leg links the artifacts into ELF files. Object
bytes in the native rows are the relocatable units from the compiler. The ELF
size includes alignment, the engine, the reader, and static ICU for the Hermes
embedding. This trial does not measure installed mobile packages.

A separate source-history check found the optional heap serializer in the
[0.9.0 source](https://github.com/facebook/hermes/blob/v0.9.0/include/hermes/VM/Serializer.h).
The source was deleted in [the removal commit](https://github.com/facebook/hermes/commit/6c4ac7e3b4120a659110e6da69a68399bcd54b57).
The version used here has JSI value serialization and a profiler's heap graph.

## Reproduce on x86-64 Linux

Use Rust 1.97.0, Bun 1.3.14, GCC 13.3, CMake, Ninja, Python, ICU, terminfo and binutils.
Choose a logical CPU allowed by your affinity and keep it fixed. Run these from
the repository root on a quiet host with sufficient space.

```sh
repo=$(pwd -P)
: "${TMPDIR:?Choose the scratch parent}" "${BENCH_CPU:?Choose one logical CPU}"
df -h "$TMPDIR"
scratch=$(mktemp -d "$TMPDIR/js-aot.XXXXXX")
export CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=16
cp -R trials/js-aot/. "$scratch/"
cd "$scratch"
mkdir -p packages hermes
cp bundle.mjs package.json package-lock.json packages/
npm --cache "$scratch/npm-cache" --prefix "$scratch/packages" ci --ignore-scripts --no-audit --no-fund
curl -fLsS https://codeload.github.com/quickjs-ng/quickjs/tar.gz/refs/tags/v0.10.1 -o quickjs.tar.gz
tar -xzf quickjs.tar.gz
curl -fLsS https://codeload.github.com/facebook/hermes/tar.gz/d412d3bd851278712c20cca25d094e32641a0465 -o hermes.tar.gz
tar -xzf hermes.tar.gz --strip-components=1 -C hermes
cmake -S quickjs-0.10.1 -B quick-build -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_FLAGS_RELEASE="-O3 -DNDEBUG"
cmake --build quick-build -j 16
cmake -S quickjs-0.10.1 -B quick-lean-build -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_FLAGS_RELEASE="-O3 -DNDEBUG" -DQJS_DISABLE_PARSER=ON
cmake --build quick-lean-build -j 16 --target qjs
cmake -S hermes -B hermes-build -G Ninja -DCMAKE_BUILD_TYPE=Release \
  -DHERMESVM_EXCEPTION_ON_OOM=true -DHERMES_ENABLE_RTTI=true \
  -DHERMES_ENABLE_DEBUGGER=false -DHERMES_BUILD_SHARED_JSI=false \
  -DHERMES_ENABLE_TEST_SUITE=false -DHERMES_ENABLE_INTL=false \
  -DHERMES_UNICODE_LITE=false -DHERMES_USE_STATIC_ICU=true \
  -DHERMES_BUILD_APPLE_FRAMEWORK=false -DCMAKE_POSITION_INDEPENDENT_CODE=ON
cmake --build hermes-build -j 16 --target hermesc hermesvm_a hermesvmlean_a shermes

python3 fixtures.py "$repo"
cat >> probe/Cargo.toml <<'TOML'

[[bin]]
name = "aot-exact"
path = "src/aot.rs"

[[bin]]
name = "aot-exact-embedded"
path = "src/embedded.rs"
TOML
cp aot.rs embedded.rs probe/src/
cargo +1.97.0 build --release --offline --manifest-path probe/Cargo.toml \
  --target-dir "$repo/target" --bin aot-exact --bin g1-exact
"$repo/target/release/g1-exact" generate
bun packages/bundle.mjs "$repo" "$scratch"
python3 make-input.py
bash build-native.sh
mv a.out aot-hermes
python3 build-artifacts.py "$repo/target/release/aot-exact"
bash embed.sh
cargo +1.97.0 build --release --offline --manifest-path probe/Cargo.toml \
  --target-dir "$repo/target" --bin aot-exact-embedded

python3 typed-fixtures.py
for job in j1-1 j1-2 j1-4 j3 j7 count j8; do
  hermes-build/bin/shermes -O -exported-unit=unit -c \
    -o "typed/$job.untyped.o" "input/$job.source.js"
  bash build-native.sh -DNATIVE_UNIT=sh_export_unit "typed/$job.untyped.o" \
    -o "typed/$job.untyped.bin"
done
for job in j1-1 j3 j7 count.any; do
  hermes-build/bin/shermes -O -typed -parse-ts -exported-unit=unit -c \
    -o "typed/$job.o" "typed/$job.ts"
  exe="typed/$job.typed.bin"
  if [ "$job" = count.any ]; then exe=typed/count.typed-any.bin; fi
  bash build-native.sh -DNATIVE_UNIT=sh_export_unit "typed/$job.o" -o "$exe"
done
for job in count j1-2 j1-4 j7.view; do
  if hermes-build/bin/shermes -O -typed -parse-ts -c -o "typed/$job.refusal.o" "typed/$job.ts"; then
    exit 1
  fi
done

for variant in base extra embed native; do
  taskset -c "$BENCH_CPU" python3 measure.py "$repo/target/release/aot-exact" \
    "$variant-readings.jsonl" 11 "$variant"
done
bun purity.mjs
bun actual-tide.mjs "$repo/contract/cli/tests/tide/app/app.ts"
```

The spelling `-lazy -O -emit-binary` makes eager `-Og` artifacts in this
release. Compare one with an explicit `-Og -eager` build using `cmp`. The
`lazy-source` and `lazy-bundle` run the source compiler's actual
`ForceLazyCompilation` setting.

## Guarded J1 only in a test build

The test assembly uses the mono-shape fixture's verified bytecode. It lets the
generic path initialize the J1 heap, checks the layout and inline slots, reads
three guarded numeric values and compiles the remaining pure loop with ordinary
Rust. Other shapes, nonnumeric tags and insufficient fuel go to generic bytecode
before any effects. The test compares answers and fuel and does not enter the
normal library build.

```sh
python3 prepare-specialization.py "$repo" "$scratch"
export AOT_J1_BYTECODE="$scratch/input/j1-1.source.exact"
AOT_J1_SHA256=$(sha256sum "$AOT_J1_BYTECODE" | cut -d ' ' -f 1)
export AOT_J1_SHA256 AOT_J1_VARIANT=specialized
cd "$repo"
cargo test --release --offline --locked -p exact-js-vm --lib \
  --config "build.rustc-wrapper='$scratch/j1-trial/rustc-wrapper'" \
  aot_trial -- --nocapture
```

Use the exact test executable path printed by Cargo as the argument to
`specialization-readings.py`, run that script under the same `taskset` and save
its JSONL beside the other sample files. Run `summarize.py` over the sample files
to produce the summary CSV. The optional `fill-floor` group checks the last byte
of J7 after allocation, fill and update. It skips the full checksum to measure a
floor for the time any optimization of that checksum can save.
