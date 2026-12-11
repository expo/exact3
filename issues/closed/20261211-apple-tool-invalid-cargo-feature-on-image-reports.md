# iOS `optional_feature_archive_args` passes nonexistent `exact-apple-session/*` feature to `exact-apple-image-reports`

**Status:** Closed
**Systems:** apple/tool (`src/build/swift_hooks.rs`, `src/build/swift_link.rs`), apple/image-reports (`Cargo.toml`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Added opt-in `gestures` and `ibex-carrier` forwarding features to `apple/images/Cargo.toml` and `apple/image-reports/Cargo.toml`, and updated `optional_feature_archive_args` in `apple/tool/src/build/swift_hooks.rs` to pass top-level feature names to `exact-apple-image-reports` while keeping zero cost when unselected.
**Severity:** P0
**Related:** LLP 1184 (feature-flag and link-unit seams), LLP 1215.002 D2, LLP 1208 D4, RULES.md P9

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

When a non-core iOS app combines `<image>`, `<list>`, and either `gesture="..."`/reorder or a bundled `app.ibc`, `select_piece` chooses `image_reports` (`exact-apple-image-reports`). `optional_feature_archive_args` (`apple/tool/src/build/swift_hooks.rs:179-191`, `swift_link.rs:374-375, 435-442`) passes `--features exact-apple-session/gestures` (or `exact-apple-session/ibex-carrier`) to `exact-apple-image-reports`, whose `apple/image-reports/Cargo.toml:1-12` depends only on `exact-apple-images` and not directly on `exact-apple-session`.

### Reachable trigger
1. Build any non-core iOS app containing `<image>`, `<list>`, and either a gesture/reorder binding or `app.ibc`.
2. Or run `cargo check --locked -p exact-apple-image-reports --features exact-apple-session/gestures`.

### Actual vs. expected
- **Actual:** Cargo fails immediately with `error: the package 'exact-apple-image-reports' does not contain this feature: exact-apple-session/gestures` (confirmed by running `cargo check`).
- **Expected:** Expose/forward the optional features through `exact-apple-images` / `exact-apple-image-reports` (or pass the valid package feature syntax accepted by `exact-apple-image-reports`), keeping zero cost when unused under P9.
