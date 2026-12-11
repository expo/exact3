# `@exact/webview` `validate_segment` accepts `"."`, letting `delete_partition` / `clear_partition_data` wipe all app partitions or the store root

**Status:** Closed
**Systems:** modules/packages (`modules/packages/webview/src/lib.rs`, `modules/packages/webview/swift/ExactWebViewProfileHelpers.swift`, `modules/packages/webview/android/ExactWebViewProfileHelpers.kt`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Rejected leading/trailing dots (including `.` and `..`) in Rust `validate_segment`, Swift `exactPartitionUUID`, and Kotlin `validatePartitionSegment`, and updated `PartitionStore::clear_partition_data` to inspect `entry.file_type()` instead of following symlinks via `Path::is_dir()`.
**Severity:** P0
**Related:** LLP 1184 (trust boundaries, path traversal, copy-paste drift), LLP 1172.008.000 §3.1

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`validate_segment` in `modules/packages/webview/src/lib.rs:121-134` checks `!value.contains("..")` and restricts characters to ASCII alphanumeric, `-`, `_`, and `.`, which permits the single-dot segment `"."`. `PartitionStore::delete_partition` and `clear_partition_data` (`src/lib.rs:159-163,228-239,259-262`) join `self.root.join(app_id).join(partition_id)`, so `partition_id = "."` resolves to the entire app directory and `app_id = "."`, `partition_id = "."` resolves to `self.root`. Additionally, `clear_partition_data` at line 233 uses `p.is_dir()` (which follows symlinks) instead of `entry.file_type()?.is_dir()`. Sibling validators `ExactWebViewProfileHelpers.swift:15-24` and `ExactWebViewProfileHelpers.kt:14-26` share the same `"."` acceptance gap.

### Reachable trigger
Call `PartitionStore::delete_partition("com.example.app", &admin_grants, &PartitionKind::Persistent(PartitionKey { app_id: "com.example.app".into(), partition_id: ".".into() }))`, or invoke `NativeWebViewHost::call_through_door` `"deletePartition"` with `partitionId: "."`.

### Actual vs. expected
- **Actual:** `validate_segment(".")` succeeds and `delete_partition` deletes the entire `com.example.app` directory (every persistent partition of the app), or the entire store root if `app_id == "."`; `clear_partition_data` also follows symlinks via `p.is_dir()`.
- **Expected:** Reject `"."` (and any leading/trailing dot or dot-only segment) in Rust, Swift, and Kotlin segment validators, and inspect `entry.file_type()` without following symlinks in `clear_partition_data`.
