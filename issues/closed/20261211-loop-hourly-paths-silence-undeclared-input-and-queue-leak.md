# `loop/src`: Hourly `paths` silence `undeclared-input` for blocking units, and queue integration worktree leaks ignored files across submissions

**Status:** Closed
**Systems:** loop (`loop/src/units.rs`, `loop/src/checks/declared.rs`, `loop/src/receipt.rs`, `loop/src/queue.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Updated `loop/src/checks/declared.rs` to validate out-of-package includes and build scripts against each blocking unit's own declared `paths` instead of pooled hourly `units.inputs`, updated blocking unit tables (including `apple-tool-account-simulator.toml`) to declare their compiled outside inputs, and updated `queue.rs:integration` to run `git clean -ffdxq -e /target -e /game/target -e /gpu/target`.
**Severity:** P1
**Related:** LLP 1184 (two sources of truth, fail-open, incomplete reset and recycled reuse)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

1. **Hourly `paths` bypass `undeclared-input` checks (`loop/src/units.rs:478-486`, `loop/src/checks/declared.rs:21-38,107-115`, `loop/src/receipt.rs:462-466`):** `Units::load_with` pools `paths` from both blocking and hourly units into `units.inputs[package]`, and `checks/declared.rs` checks out-of-package `include*!`/`#[path]` and build scripts only against `units.inputs[package]`. Yet blocking units select and receipt strictly on their own `paths` (`receipt_paths`). Live repository hit: `exact-apple-tool`'s blocking unit `apple-tool-account-simulator.toml` compiles `apple/tool/src/build/account_origin.rs:16-17` (`include_str!("../../../account-origin/swift/Hooks.swift")`), which is absent from its `paths`; `scripts/gate check` emits zero `undeclared-input` findings because hourly units declare `"apple/account-origin"` / `"apple"`, so editing `Hooks.swift` neither selects nor invalidates `apple-tool-account-simulator`.
2. **Queue integration worktree poisoning (`loop/src/queue.rs:622-638,478-487`):** `integration()` cleans the persistent worktree with `git clean -ffdq`, which preserves ignored files outside `target/`. If a rejected submission's test writes an ignored file under a blocking unit's `paths` (even when caught as `tree-changed`), that file remains in the integration worktree forever and poisons subsequent clean submissions.

### Reachable trigger
1. Run `exact-loop check` on a blocking unit (such as live `apple-tool-account-simulator`) whose package includes an out-of-package file covered only by an hourly unit's `paths`, then edit that file and run `exact-loop gate`.
2. Submit a branch to `exact-loop queue submit` whose test writes an ignored file under a blocking unit's `paths` (rejected), then submit a clean branch.

### Actual vs. expected
- **Actual:** `exact-loop check` misses `undeclared-input` (live hit on `Hooks.swift`); the subsequent clean submission fails with `re-run: inputs` due to the rejected submission's leftover ignored file.
- **Expected:** Validate every blocking unit's declared inputs against its own blocking `receipt_paths` (not pooled hourly paths), and purge ignored files outside preserved build caches (e.g., `git clean -ffdx -e /target`) when resetting the queue integration worktree.
