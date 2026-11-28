# Reproduce the LLP 1189 Linux reading

The harness runs Exact and two JavaScript interpreters, each in a release runner of its
own, every process pinned to the same logical CPU, with the engines' starting order
rotated within each workload and sample.

**One workload, the same for every engine.** Each workload is one body: the generated
fixtures are written by `exact-js-bench generate`, and the package workloads are bundled
once by `js/conformance/benchmarks.mjs` into an ES module body with no exports. Each
engine's form is that body between fixed wrappers: Exact's form appends an export list,
the first baseline's appends the global bindings it reads, and Hermes's wraps the body
and those bindings in a strict function before `hermesc -O` compiles it.
`bodies.json` records the digest of every body and form. The package bodies install the
same host bindings on every engine: a frozen `console` whose every method fails and a
`URL` constructor that fails, and a call's answer counts only if neither was reached.
Zod runs with `z.config({jitless: true})`, so no engine probes code generation.

**The clock.** Every engine evaluates the module before its clock starts (Exact calls
its initializer explicitly). A timing runs from the call to the checked answer and is
read before anything else; a check that is not the answer (the J2 callee's rows, the
incoming seam leg's retained rows) runs after the clock. Cold is the first call after
evaluation; warm is the eleventh, after ten of the same call, in a fresh process. Each
J2 seam leg runs in its own runtime with the same warm-up history. J8 times realm
creation through the first checked answer, with the realm alive when the clock is read.
Exact runs at the design's 64 MiB heap limit (`EXACT_JS_HEAP_MIB` changes it) with call
fuel of 2,000,000,000, above what any workload spends; the design's default call fuel
of 1,000,000 would stop J4 to J6.

**The collector** expects, for every engine, workload and mode, an exact list of rows,
and refuses a run whose rows are missing, extra or mislabelled. It exits nonzero when a
cell lacks any of its samples. It does not judge a bar: `bars.py <bar>` checks one
(`throughput`, `seam`, `launch`, `snapshot-size`, `memory`) against the results and
exits nonzero when the bar misses.

| Workload | Input and checked result |
|---|---|
| J1 | 8,192 dot products on instances with 1, 2 and 4 layouts, with the sum checked. |
| J2 | 512 and 4,096 six-field rows. The callee prepares resident rows before timing and checks all fields after it. The seam legs read both directions and the checked transform over Exact's typed values, the host JSON path and Hermes HostObject rows. |
| J3 | Byte-for-byte round trips through JSON.parse and JSON.stringify, at 1 and 4 MiB. |
| J4 | 10,000 nested Zod records, checking the number, string and boolean of each returned value. |
| J5 | An Effect generator running 10,000 increment steps. |
| J6 | Marked rendering about 200 KB of Markdown, with the entire HTML answer checked. |
| J7 | A new 16 MiB Uint8Array filled with 3, with one byte changed. The checksum must be 50,331,652. |
| J8 | 512 and 1,400 strings, with the sum of their lengths checked, from evaluation and from a launch snapshot; the baselines from source and from bytecode. Exact also checks that a caught host call or session read discards the launch snapshot. |
| Package operation | The pinned matrix's Zod record parse with an exact one-field answer. |

**Memory** (`memory.py`): for J4 and J5, each engine's peak resident memory after one warm
call, compiled in the measured process and from bytecode compiled by another process,
and Exact at 64 and 256 MiB, with each run's completion and the process baselines.

**Counts** (`counts.py`): a release build with debug assertions
(`target/js-counts`) counts, for one warm call, the VM's instructions by opcode, calls by
callee kind and route, frames, allocations and bytes by record kind, cache hits and
misses, shape walks, dictionary scans, prototype steps, attribute, feedback and string
table probes, fuel checks and suspended-frame words, and the realm's holdings at its
largest charge. The script divides the release warm median over them. The baselines
report what they expose without editing: Hermes's heap statistics around the call, and
the first baseline's live memory usage after it; neither counts instructions.

**Per kind** (`micro.py`, run on its own after `run.sh` has prepared the inputs): a
million of one call kind (closures of 0, 1, 3 and 8 arguments, a prototype method, a bound
function, a native built-in, a getter, `new`, a generator's `next`, `apply`, spread) or one
allocation kind (objects of 0, 1, 4 and 16 properties, arrays of 0, 4 and 64 elements, a
closure, a concatenation, a bound function, an iterator result, a generator object, a
promise), and a computed-key store, each the same body for every engine
(`js/bench/src/micro.rs`), timed as the eleventh warm call and given as nanoseconds each
after the `loop` job is subtracted, with the VM's counts for each beside. An engine whose
optimiser removes an unused allocation reads near zero.

```sh
python3 js/bench/reading/micro.py target/js-reading target/release/exact-js-bench \
    target/js-counts/release/exact-js-bench target/js-reading/micro
```

**The first baseline** is built from its pinned archive (`EXACT_JS_FIRST_ARCHIVE`, version
0.10.1, SHA-256 `4e917eea3bb6051a0551fdd3aac45199ff705fa08920c15b824a08c5fbb032e4`),
unpacked into a fresh tree and configured in a fresh CMake `Release` build. `prepare.py`
records the version, build type, the library's optimisation and assertion flags from the
compile commands, and the allocator from its symbols in `first-build.json`, and refuses a
build that differs from the pinned one. Hermes is the vendor crate's verified offline
release bundle (compiler 1.0.0, HBC 99).

Linux x86-64 with Rust, CMake, Ninja, a C++20 compiler, Python 3, Brotli and Bun:

```sh
export CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=16 CARGO_NET_OFFLINE=true
export HERMES_LEAN_SYS_OFFLINE=1 EXACT_JS_FIRST_ARCHIVE=<path to quickjs-v0.10.1.tar.gz>
export BENCH_CPU=91
cargo build --locked --release -p exact-js-bench --bins
cargo build --locked --release -p exact-js-bench --bin exact-js-bench \
    --target-dir target/js-counts --config profile.release.debug-assertions=true
cargo test --offline --locked --manifest-path vendor/ibex/crates/hermes-lean-sys/Cargo.toml \
    --target-dir target/g1-hermes-bundle --no-fail-fast
(cd js/conformance && bun install --frozen-lockfile --ignore-scripts --cache-dir ../../target/js-sdk-cache)
bash js/bench/reading/run.sh
python3 js/bench/reading/bars.py throughput
```

`run.sh` writes inputs and results under `target/js-reading` (`EXACT_JS_READING_DIR` names
another directory). Bun resolves the packages from the lockfile; a disconnected machine
needs the populated cache. Set `BENCH_SAMPLES=5` for a five-sample reading. A complete
warm reading gives J1 one vote using the geometric mean of its three shapes. G1 uses J1,
the 4 MiB J3 and J7. G2 uses J1 and J3 through J7. The companion mean substitutes the
1 MiB J3. Every throughput ratio is baseline median divided by Exact median.
