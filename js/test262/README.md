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
cargo run --release -p exact-js-test262 --bin test262-rust-vm -- verify
```

`verify` checks the commit (when the directory is a git checkout) and the
SHA-256 over one `path<TAB>size<LF>` line per file below `test/` and
`harness/`, sorted, against `suite.toml`, and refuses a mismatch by name.

## Running

`run` verifies the checkout, runs every selected test (each `.js` file below
`test/` except `_FIXTURE` files and `test/staging/`) in worker processes, one
per two cores unless `--jobs N`, prints totals by area, by directory, by first
failure reason and by `features` entry, and compares the per-directory counts
with `ledger/<engine>.txt`. A count that differs fails; once a change is
intended, `--write-ledger` records the run. `--records FILE` writes each
test's state.

Each test file ends in one state: passed, failed (with the first difference),
refused (with the engine's code), trapped (a limit, a panic or a crash),
timed out (20 s), or unsupported (a `features` entry or sloppy mode the
engine declares it does not run).

## The sample

`tests/sample/` holds one selected test in 128, in path order from the first,
and every test whose negative phase is runtime or resolution, with the
harness files and module fixtures they name and the suite's licence. Each
file is the suite's text with its metadata `author` line dropped. `cargo test
-p exact-js-test262` runs it without the checkout and compares it with
`tests/sample/ledger-rust-vm.txt`. `sample OUT` draws it again.

## Another engine

An engine's crate implements `Engine` and adds a binary whose `main` calls
`exact_js_test262::cli::main_for(&TheEngine)`.
