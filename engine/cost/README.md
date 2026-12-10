# Engine cost

Shared retired-instruction measurement and scaling-law harness for `engine/api` on arm64 macOS (`LLP 1172.005` E18). This crate is test tooling; apps do not depend on it. Complete `CoreEngine` product cost laws live in `engine/core-cost/`.

Run from the repository root, using this worktree's `target/`. Measuring tests are ignored in debug builds:

```sh
cargo test --release -p exact-engine-cost -- --test-threads=1
cargo test --release -p exact-engine-cost -- --ignored --exact tests::wide_tests::window_tests::window_move --test-threads=1 --nocapture
cargo test --release -p exact-engine-cost -- --ignored --exact rows::row_publication_phases --test-threads=1 --nocapture
cargo test --release -p exact-engine-cost -- --ignored --exact tests::seeded_quadratic_acceptance_fails --test-threads=1
```

The last command above must fail.

Never run measured commands concurrently: the counter covers this process. An unavailable `proc_pid_rusage` v4 instruction counter refuses with its fix.

- `src/counter.rs` and `src/resident.rs` provide the `measured` bracket and resident allocator (also included by `layout/block/tests/bounded_runs.rs`).
- `src/lib.rs` and `src/rows.rs` provide `Font`, `Sample`, `run`, `run_with`, `rows_plan`, `rows_run`, `law`, `ceiling`, and `calibration` for `engine/core-cost/`, `apple/inputs/`, and `runner/tests/txn_refusal/`.
- `src/turn_tests.rs`, `src/wide_tests.rs`, and `src/window_tests.rs` verify `CoreEngine` turn retention, widened shape interactions, virtualized list window laws, and seeded negative refusals.
