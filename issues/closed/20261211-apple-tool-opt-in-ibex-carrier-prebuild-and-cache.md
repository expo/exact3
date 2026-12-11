# `exact-apple-tool` rebuilds opt-in `ibex-carrier` archive via Cargo on cold builds without an opt-in prebuild verb

**Status:** Closed
**Resolution:** Added opt-in `exact-apple-tool prebuild simulator|device --ibex-carrier` in apple/tool/src/{main,build}.rs without adding any work to default prebuild (P9).
**Systems:** apple/tool (`src/main.rs`, `src/build/swift_hooks.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P3
**Related:** LLP 1208, LLP 1172 (P9)

Verification: verified by running at `7736324c1`.

Full-stack iOS builds linking an `app.ibc` carrier (`ibex-carrier`) invoke `optional_feature_session_archive` on demand, which runs a cold Cargo build into `target/skelios/<catalogue>-ibex` taking **75–93 s** on the first build (vs. ~14 s once warm). Under `P9`, default `exact-apple-tool prebuild simulator|device` must NOT pay this cost for pure Contract+Rust apps, but CI/dev environments that build `ibex-carrier` apps currently have no opt-in prebuild command to warm the `ibex-carrier` staticlibs ahead of time.

### Expected
Keep default `exact-apple-tool prebuild simulator|device` untouched (`P9`), and add an explicit opt-in flag (e.g. `exact-apple-tool prebuild simulator --ibex-carrier`) that pre-warms the `ibex-carrier` session/images/shown archives in their existing `target/skelios/<catalogue>-ibex` cache directory.
