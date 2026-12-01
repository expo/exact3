# Reproduce the LLP 1189 Linux reading

The harness runs Exact, Hermes and, when its archive is named, a first baseline interpreter,
each in a release runner of its own, every process pinned to the same logical CPU, with the
engines' starting order rotated within each workload and sample.

**One workload, the same for every engine.** Each workload is one body: the generated
fixtures are written by `exact-js-bench generate`, and the package workloads are bundled
once by `js/conformance/benchmarks.mjs` into an ES module body with no exports. Each
engine's form is that body between fixed wrappers: Exact's form appends an export list,
the first baseline's appends the global bindings it reads, and Hermes's wraps the body
and those bindings in a strict function before `hermesc` compiles it.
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
| J8 | 512 and 1,400 strings, with the sum of their lengths checked, from evaluation and from a launch snapshot; the first baseline from source and from bytecode, Hermes from bytecode. Exact also checks that a caught host call or session read discards the launch snapshot. |
| Package operation | The pinned matrix's Zod record parse with an exact one-field answer. |

**Memory** (`memory.py`): for J4 and J5, each engine's peak resident memory after one warm
call, compiled in the measured process and from bytecode compiled by another process
(Hermes from bytecode only), and Exact at 64 and 256 MiB, with each run's completion and the process baselines.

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
after the `loop` job is subtracted, with the VM's counts for each beside. Each answer uses the measured result. The object and array jobs compare consecutive identities
and read back the values they store. The reader checks the input manifest against the runner's
workload list and requires at least eleven checked samples from every engine. With
`--before BINARY REVISION` it interleaves a second build of the VM with the same workload
bodies. The results retain each sample and the loop-subtracted median and range in nanoseconds.

```sh
python3 js/bench/reading/micro.py target/js-reading target/release/exact-js-bench \
    target/js-counts/release/exact-js-bench target/js-reading/micro
```

**Hermes** is the one `js/hermes-sys` links, in its speed profile (`o3-nointl`): the lean VM,
which runs bytecode and has no compiler, with `Intl` off, out-of-memory exceptions on and the
crate's external-memory patch, compiled `-O3 -DNDEBUG`. `EXACT_HERMES_SOURCE` names the files
of Hermes commit `6badada76`: a clone of the Hermes repository checked out at that commit, or
`git archive` of it unpacked. The pin is the SHA-256 over every file's path and the SHA-256 of
its contents, in path order, leaving out repository metadata (any `.git`), so every clean
checkout and export of the commit agrees; `prepare.py` refuses a tree whose digest differs. It
copies exactly the digested files into `target/g1-hermes-src`, digests the copy again, applies
`js/hermes-sys/patches/external-memory-cap.patch`, builds the archives with CMake into
`target/g1-hermes-build`, lays them out as `js/hermes-sys` reads them in `target/g1-hermes-thin`,
builds that crate against them, and links the adapter with the archives and `hermesc` the crate
resolves. The compiler flags are the harness's: CMake is given empty `CMAKE_C_FLAGS` and
`CMAKE_CXX_FLAGS` and `-O3 -DNDEBUG` for `Release`, `CC`, `CXX`, `CFLAGS`, `CXXFLAGS`,
`CPPFLAGS` and `LDFLAGS` are not passed to any build, and a kept build configured with other
settings, compiler or CMake is deleted and configured afresh. Preparation never downloads:
CMake runs disconnected, Cargo `--offline`, and the unit installs the workloads' packages with
`bun install --offline`, so a missing crate or package fails naming it. Preparation removes
`target/g1-first-src`, `target/g1-first`, `target/g1-hermes-src`, `target/g1-hermes-build`,
`target/g1-hermes-thin` and the reading's `results`; an input inside one of them, or holding
one, is refused before anything is removed. On Linux the VM's Unicode layer calls the system ICU, linked dynamically. It records
the source and patch digests, the build type, the library's flags, CMake's C++ flags and the `Intl` and
out-of-memory settings in `hermes-build.json`, and refuses a build that differs from the pinned
one. Bytecode is compiled with the product's flags (`-O -emit-binary -Xes6-block-scoping
-emit-async-break-check`). Because the lean VM has no compiler, Hermes has no source legs: J8
and memory read it from bytecode only. No workload body reaches `Intl`, `toLocaleString` or
`localeCompare`, so every body runs unchanged without `Intl`.

**The first baseline** runs when `EXACT_JS_FIRST_ARCHIVE` names its pinned archive (version
0.10.1, SHA-256 `4e917eea3bb6051a0551fdd3aac45199ff705fa08920c15b824a08c5fbb032e4`). It is
unpacked into a fresh tree and configured in a fresh CMake `Release` build. `prepare.py`
records the version, build type, the library's optimisation and assertion flags from the
compile commands, and the allocator from its symbols in `first-build.json`, and refuses a
build that differs from the pinned one. Without the archive, the reading runs Exact and
Hermes, `baselines.json` says so, and no script starts the first baseline: the throughput bar
judges every Hermes floor and prints each first-baseline floor as unmeasured. `bars.py` exits
1 when a floor misses, 2 when none misses but one is unmeasured, and 0 when the bar holds.

**The load.** Pick a logical CPU whose SMT sibling is also idle and name it in `BENCH_CPU`;
every row carries the one-minute load average, and `summary.json` gives each cell's range.

Linux x86-64 with Rust, CMake, Ninja, `patch`, a C++20 compiler, the system ICU, Python 3,
Brotli and Bun:

```sh
export CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=16 CARGO_NET_OFFLINE=true
export EXACT_HERMES_SOURCE=<the files of Hermes commit 6badada76, outside target/>
export EXACT_JS_FIRST_ARCHIVE=<the first-baseline archive with the SHA-256 above>   # optional
export BENCH_CPU=16
cargo build --manifest-path js/Cargo.toml --target-dir target --locked --offline --release -p exact-js-bench --bins
cargo build --manifest-path js/Cargo.toml --locked --offline --release -p exact-js-bench --bin exact-js-bench \
    --target-dir target/js-counts --config profile.release.debug-assertions=true
(cd js/conformance && bun install --frozen-lockfile --ignore-scripts --offline --cache-dir ../../target/js-sdk-cache)
bash js/bench/reading/run.sh
python3 js/bench/reading/bars.py throughput
```

`run.sh` writes inputs and results under `target/js-reading` (`EXACT_JS_READING_DIR` names
another directory). For an interleaved comparison, pass
`--before BINARY INPUT_DIR` to `measure.py`, using bytecode and checkpoints prepared by
each build. Point `memory.py` at the same result directory to measure both builds in
alternating order, with at least eleven samples per configuration. Bun installs the packages from the lockfile and the
populated cache only; fill the cache once with the same command without `--offline`. Set `BENCH_SAMPLES=5` for a five-sample reading. A complete
warm reading gives J1 one vote using the geometric mean of its three shapes. G1 uses J1,
the 4 MiB J3 and J7. G2 uses J1 and J3 through J7. The companion mean substitutes the
1 MiB J3. Every throughput ratio is baseline median divided by Exact median.
