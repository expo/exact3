# `js/ts-build` path containment gaps in `tsc --listFiles` lexical `starts_with` and `node_modules` `package.json` traversal

**Status:** Closed
**Systems:** TypeScript build checker and snapshotter (`js/ts-build/src/check.rs`, `js/ts-build/src/snapshot.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Rejected `Component::ParentDir` and verified canonicalized containment against `stage` (or canonicalized `checker` stdlib directory) for every `tsc --listFiles` path in `check.rs`, and added `normalize_within_dir` in `snapshot.rs` so `package.json` entry targets and package subpaths stay strictly inside `pkg_dir`.
**Severity:** P1
**Related:** LLP 1184 (Trust boundary, Path containment), LLP 1207 D3

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Two path-containment checks in `js/ts-build` fail to confine resolved paths to their intended roots:
1. **`js/ts-build/src/check.rs:72-85`:** Checks `path.starts_with(stage)` purely lexically without canonicalizing or rejecting `Component::ParentDir`, so `Path::new("/tmp/stage/sub/../../outside.d.ts").starts_with("/tmp/stage")` evaluates to `true`.
2. **`js/ts-build/src/snapshot.rs:355, 408-417`:** `normalize_relative(&pkg_dir.join(cleaned))` allows a `node_modules/pkg/package.json` entry such as `"main": "../../app_secret.ts"` to traverse out of `node_modules/pkg` into `self.app` or sibling packages, staging unimported files from `app_dir`.

### Reachable trigger
1. Have `tsc --listFiles` emit a path containing `..` components under `stage` (e.g. `/tmp/stage/sub/../../outside.d.ts`).
2. Author or install a dependency `node_modules/pkg/package.json` with `"main": "../../app_secret.ts"` and run TypeScript snapshotting/building.

### Actual vs. expected
- **Actual:** `check.rs` treats paths escaping `stage` via `..` as contained within `stage`, and `snapshot.rs` resolves `package.json` entry points outside `node_modules/pkg` into `self.app` or sibling packages.
- **Expected:** Reject `Component::ParentDir` (and canonicalize/verify containment) in `check.rs`, and confine every `package.json` resolved entry in `snapshot.rs` strictly inside its own `pkg_dir`.
