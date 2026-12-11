# macOS image-only apps have a Rust-vs-Swift scene schema and `ExactSceneTextStyle` ABI mismatch (`schema 23` vs `schema 21`)

**Status:** Closed
**Systems:** host/macos (`src/build.rs`), apple/tool (`src/build/core_product.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Passed `selected.typography || selected.archive_plan.images` to `scene_headers(...)` in `host/macos/src/build.rs` so macOS image-only apps emit `ExactSceneTextStyle` and schema 23 matching the Rust `--cfg exact_typography` flags in `core_product.rs`.
**Severity:** P0
**Related:** LLP 1184 (two sources of truth; cross-boundary ABI), LLP 1252 D1, RULES.md P3

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`apple/tool/src/build/core_product.rs:565` adds `--cfg exact_typography` to the Rust build whenever `images == true` (producing scene `schema 23`), whereas `host/macos/src/build.rs:137-159, 437-445` passes `selected.typography == false` to `scene_headers(...)` when an app uses `<image>` without typography, native hints, or vectors (producing `Scene.h`/`Scene.swift` for `schema 21`).

### Reachable trigger
1. Run `exact build macos` on a Contract app containing `<image>` and no typography, native hints, or vector nodes (confirmed by running `select_for_plan`, `preview_recipe_args`, and `scene_headers`: Rust compiles with `--cfg exact_typography` for `schema 23` while Swift headers are generated for `schema 21`, header length 4549 vs 4773).

### Actual vs. expected
- **Actual:** Rust and Swift disagree on scene schema version (`23` vs `21`) and `ExactSceneTextStyle` struct layout, causing `exact_snapshot_apply` refusal or C ABI UB.
- **Expected:** Pass the exact same effective `typography` flag (`selected.typography || selected.images`, matching `core_product.rs:565`) to both Rust `--cfg` flags and `scene_headers(...)`.
