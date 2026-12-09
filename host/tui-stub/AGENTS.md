# host/tui-stub/: standalone Contract + TypeScript TUI runtime and packager

Budget: 300 tokens. Governs: LLP 1211.001-1211.004, LLP 1211, P9, P11, P12.

- `exact-tui-stub` is the prebuilt single-file TUI runtime (`host/terminal` owns TTY, signals, and poll loop; `ibex-standalone` runs in embedded host mode on a dedicated worker thread). It links zero compiler code (`0 B` of `contract` or `ibex-compile`).
- `exact-tui-build` compiles a `Profile::Terminal` `.contract` plan and multi-file TypeScript/ESM/CJS entry natively via `ibex-standalone`, optionally snapshots the module namespace (`--snapshot`), and appends an `IBEXBIN1` trailer + VFS (`/$ibex/terminal.plan`, `/$ibex/tui.mode`). Invoked via `exact tui build|dev` (`cli/src/tui.rs`).
- **Boundary:** Keep core `exact` toolchain/session/platform verbs in native Rust (`cli/`). Use `exact-tui-stub` for interactive Contract + TypeScript TUIs and dashboards layered on top.
- **Checks:** `cargo test -p exact-tui-stub` and `cargo test -p exact-tui-stub --features net --test serve_integration`. Rebuild stripped stubs with `./host/tui-stub/build-stubs.sh`.
