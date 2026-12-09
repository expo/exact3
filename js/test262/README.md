# Test262 over the realm interface

`exact-js-test262` runs the public ECMAScript conformance suite, pinned to the
commit in `suite.toml`, over any engine that implements `Engine`
(`src/lib.rs`). It is test-only; no product depends on it.

## The checkout

The suite is an external input, never checked in. Fetch it once and name its
directory in `EXACT_TEST262_DIR`:

```sh
git clone https://github.com/tc39/test262 "$DIR"
git -C "$DIR" checkout 4db99ac4dc8924279ae07ed3246385924e878519
export EXACT_TEST262_DIR="$DIR"
cargo run --manifest-path js/Cargo.toml --release -p exact-js-test262 --bin test262-rust-vm -- verify
```

`verify` checks the tree against `suite.toml` and refuses a mismatch by name:
the file count, and the SHA-256 over one `path<TAB>size<TAB>sha256<LF>` line
per file below `test/` and `harness/`, sorted, where `sha256` is the digest of
the file's bytes. When the directory has git metadata (a `.git` directory, or
the `.git` file of a linked worktree, whose `gitdir` and common directory are
followed), its HEAD must resolve to the pinned commit; a HEAD that resolves to
nothing is refused.

## Running

`run` verifies the checkout, runs every selected test (each `.js` file below
`test/` except `_FIXTURE` files and `test/staging/`) in worker processes, one
per two cores unless `--jobs N`, prints totals by area, by directory, by first
failure reason and by `features` entry, and compares each directory's line
with `ledger/<engine>.txt`. A line holds the seven counts and the first 16
hex digits of SHA-256 over the sorted paths of the directory's `passed` files
and of its `passed-strict` files, so a pass swapped for another in one
directory shows. Any difference fails; once a change is intended,
`--write-ledger` records the run. `--records FILE` writes each test's state.
A worker answers each test with its path and state; a line that names
another test is a trap for the test asked, and the worker is replaced.

Each test file ends in one state:

- `passed`: every run the suite asks of the file was made, and each passed.
- `passed-strict`: the file asks for a sloppy and a strict run (it has no
  `onlyStrict`, `noStrict`, `module` or `raw` flag), the engine has no sloppy
  mode, so only the strict run was made, and it passed. An engine that runs
  both modes reaches `passed` only by passing both.
- `failed`, with the first difference.
- `refused`, with the engine's code, including an early error that only the
  engine's own wrapping of the text raises.
- `trapped`: a limit, a panic, a crash, or a worker reply for another test.
- `timed-out`: past 20 s.
- `unsupported`: a `features` entry the engine declares it does not run, a
  `CanBlock` flag it does not match, a file flagged `noStrict` on an engine
  without sloppy mode, or a call of a global function the engine's realm
  refuses (`calls eval`): a call or `new` in the test's own text whose callee,
  through parentheses and a comma sequence's last operand, is that global
  unshadowed. A test negative at parse or resolution is judged by the
  compiler before anything runs, and is never counted unsupported for a
  call.

A run passes only on the suite's terms. An early error counts for a negative
test only at its phase and type and only when its offset lies in the test's
own text, not in the harness prelude or in a wrapper; a thrown error counts
for a runtime-negative test, and a completion for a positive one, only when
the harness's `Test262:HarnessLoaded` line was printed first. A file with no
run is failed.

The design's percentage bars (LLP 1189 §7) are read as `passed` plus
`passed-strict` over the files that are not `unsupported`; the table's
`Pass %` column is that share, and the two passing states are counted apart.

## The sample

`tests/sample/` holds one selected test in 128, in path order from the first,
and every test whose negative phase is runtime or resolution, with the
harness files they include, the module fixtures they need (each fixture a
fixture names, followed through, `suite::fixtures`) and the suite's licence. Each
file is the suite's text with its metadata `author` line dropped. A drawn
test is replaced by the next selected test that fits when it, a module
fixture it names or a harness file it includes has more than 1,500 lines, or
a line with a pull-request, issue or bug-tracker link, a code-hosting link to
an account other than `github.com/tc39/`, another engine named outside a
copyright line, or an address in a private range (`suite::flagged`). `cargo test
--manifest-path js/Cargo.toml -p exact-js-test262` runs it without the checkout and compares it with
`tests/sample/ledger-rust-vm.txt` and, over `ibex3`, with
`tests/sample/ledger-ibex3.txt`. `sample OUT` draws it again. `sample` with
no directory runs the checked-in sample in worker processes, prints the
totals and compares them with the engine's sample ledger, or records it
with `--write-ledger`.

## The engines

- `test262-rust-vm`: the Rust VM (`src/rust_vm.rs`).
- `test262-ibex3`: the `ibex3` VM at the revision the root workspace pins
  (`src/ibex3.rs`, LLP 1208 Bar 2), in the carrier's production profile:
  strict code only, `eval` and `Function` refused, and the intrinsics locked
  down after the `$262` host object and before the harness and the test.
  `Temporal` is outside Bar 2's ES2024 denominator and counted unsupported,
  as is a test that calls `eval` or `Function`.
  A module test's harness runs as a script before the module graph, so it
  has loaded before any module of the graph evaluates; a module test ends
  when its evaluation promise settles once its jobs drain, and one still
  pending is refused. Only the compiler rejects a program; the compiler's
  own front end then places an early error. A rejection of the module graph
  is classified by where it arose: a static fixture's early error, a link
  error in a module the graph served, or a JSON fixture that fails to parse
  is the test's resolution error, at its first module request; a fixture the
  resolver cannot serve is refused.

- `test262-ibex3-es2024`: the same `ibex3` VM (`src/ibex3.rs`) configured to
  measure strict ES2024 language and built-in conformance (`lockdown` off,
  `eval` and `Function` still refused, `test/intl402/`, `test/annexB/`,
  strictly post-ES2024/Stage-3 proposals, `FinalizationRegistry`/`WeakRef`,
  and mobile-excluded Unicode property escape tables counted unsupported),
  compared against `ledger/ibex3-es2024.txt`.

## Another engine

An engine's crate implements `Engine` and adds a binary whose `main` calls
`exact_js_test262::cli::main_for(&TheEngine)`.
