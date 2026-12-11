# `loop/src`: Receipts omit tracked/unignored symlink targets and blocking units' package-directory ignored files, letting stale passes skip `gate`

**Status:** Closed
**Systems:** loop (`loop/src/receipt.rs`, `loop/src/gate.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Resolved targets of all `120000` symlinks (tracked, unignored, and declared ignored) in `Snapshot::read`, included blocking units' package directories in `Snapshot::extra`, and bumped receipt compatibility to `unit-inputs-v21` with the updated fingerprint.
**Severity:** P1
**Related:** LLP 1184 (under-keyed caches and unstable identity, two sources of truth)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Two under-keyed receipt bugs allow `exact-loop gate` to reuse stale passing receipts after breaking inputs change:

1. **Tracked / unignored symlinks (`loop/src/receipt.rs:302-319`, `loop/src/gate.rs:1417-1421`):** `Snapshot::read` populates `ignored_links` only from ignored untracked files, so `Inputs::input_parts` never validates or fingerprints the target blob OID of a tracked or unignored untracked symlink (`120000`) — hashing only the literal link target text (e.g., `"../other/data.txt"`).
2. **Blocking units' package directories omitted from `Snapshot::extra` (`loop/src/gate.rs:485-494`, `loop/src/receipt.rs:462-466`):** `gate.rs:486-493` derives `snapshot.extra` from `units.receipt_paths(u)`, which for blocking units returns only `unit.paths` and omits `units.packages[pkg].directory` (contrary to `loop/README.md:336-339` and `receipt.rs:241-245,293`). Every blocking unit declared with `package = "<pkg>"` (including `default:<pkg>`) fails to capture ignored files under its own package directory in receipts and `tree-changed` checks.

### Reachable trigger
1. Create a tracked symlink pointing to `../other/data.txt`, run `exact-loop gate --all` (passes), then modify `other/data.txt` so the test fails and rerun `exact-loop gate --all`.
2. In a blocking unit declared via `package = "<pkg>"`, edit an ignored file inside `<pkg>`'s directory to break the test and rerun `exact-loop gate --all`.

### Actual vs. expected
- **Actual:** In both cases `exact-loop gate --all` returns `passed: true, reused: true`, whereas `exact-loop gate --all --remeasure all` returns `passed: false`.
- **Expected:** Validate and fingerprint targets of tracked/unignored symlinks in `Inputs::input_parts`, and include `units.packages[pkg].directory` when collecting `Snapshot::extra` and `tree-changed` paths for blocking units.
