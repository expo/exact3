# Native JavaScript Runtime (`js/`)

Exact 3 runs TypeScript and JavaScript natively on `ibex3` (`vendor/ibex3`) behind `js/api`.

- Core crates in the root workspace: `js/api`, `js/admit`, `js/ibex`, `js/ibex-compile`, `js/intl`, `js/intl-collator`, `js/intl-pack`, `js/prelude`, `js/ts-build`, `js/value`.
- Standalone compliance harnesses:
  - `js/test262`: `cargo test --manifest-path js/test262/Cargo.toml` and `test262-ibex run-sample`.
  - `js/conformance`: pinned 15-bundle SDK conformance matrix (`matrix.toml`, `traces/`).
