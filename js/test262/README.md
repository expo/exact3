# Test262 over `ibex3`

`exact-js-test262` runs the public ECMAScript conformance suite, pinned to the
commit in `suite.toml`, over any engine that implements `Engine` (`src/lib.rs`).
The primary binary `test262-ibex` runs `ibex3` (`ibex-compile` + `ibex-vm`) in
Exact 3's hardened profile (`lockdown = true`, `allow_eval = false`), with
Stage-3 `Temporal` and disabled `eval`/`Function` classified as `unsupported`
per LLP 1208 D5 Bar 2 and LLP 1210.003 D3. It is a standalone, test-only crate;
no product depends on it.

## The checkout

The suite is an external input, never checked in. Fetch it once and name its
directory in `EXACT_TEST262_DIR`:

```sh
git clone https://github.com/tc39/test262 "$DIR"
git -C "$DIR" checkout 4db99ac4dc8924279ae07ed3246385924e878519
export EXACT_TEST262_DIR="$DIR"
cargo run --manifest-path js/test262/Cargo.toml --release --bin test262-ibex -- verify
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
- `unsupported`: a `features` entry or path prefix the engine declares it does
  not run (including Stage-3 `Temporal` and disabled `eval`/`Function` under
  Exact 3's hardened profile), a `CanBlock` flag it does not match, or a file
  flagged `noStrict` on an engine without sloppy mode.

A run passes only on the suite's terms. An early error counts for a negative
test only at its phase and type and only when its offset lies in the test's
own text, not in the harness prelude; a thrown error counts for a
runtime-negative test, and a completion for a positive one, only when the
harness's `Test262:HarnessLoaded` line was printed first. A file with no run
is failed.

The design's percentage bars (LLP 1208 D5 Bar 2, LLP 1210.003 D3) are read as
`passed` plus `passed-strict` over the files that are not `unsupported`; the
table's `Pass %` column is that share, and the two passing states are counted
apart.

## The sample

`tests/sample/` holds one selected test in 128, in path order from the first,
and every test whose negative phase is runtime or resolution, with the
harness files and module fixtures they name and the suite's licence. Each
file is the suite's text with its metadata `author` line dropped. A drawn
test is replaced by the next selected test that fits when it, a module
fixture it names or a harness file it includes has more than 1,500 lines, or
a line with a pull-request, issue or bug-tracker link, a code-hosting link to
an account other than `github.com/tc39/`, another engine named outside a
copyright line, or an address in a private range (`suite::flagged`).

Run the sample directly with:

```sh
cargo run --manifest-path js/test262/Cargo.toml --release --bin test262-ibex -- run-sample
cargo test --manifest-path js/test262/Cargo.toml
```

This compares against `tests/sample/ledger-ibex.txt` without requiring the
external checkout. `sample OUT` draws it again from `EXACT_TEST262_DIR`.

## Another engine

An engine's crate implements `Engine` and adds a binary whose `main` calls
`exact_js_test262::cli::main_for(&TheEngine)`.
