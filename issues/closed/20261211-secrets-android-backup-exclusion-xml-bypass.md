# `secrets`: `verify_android_backup_exclusion` is bypassed by XML comments, mismatched tags, or single-section rules

**Status:** Closed
**Resolution:** Replaced substring matching in `verify_android_backup_exclusion` (`secrets/src/lib.rs`) with XML comment stripping and structured tag/attribute inspection requiring active `<exclude domain="file|sharedpref" path="exact_secrets"/>` elements inside `<full-backup-content>` or inside both `<cloud-backup>` and `<device-transfer>` for `<data-extraction-rules>`, with regression tests in `secrets/tests/seeded.rs`.
**Systems:** secrets (`secrets/src/lib.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, fragile substring checks), LLP 1198 D2

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`verify_android_backup_exclusion` (`secrets/src/lib.rs:431-442`) validates Android backup-exclusion XML using naive substring checks rather than parsing active `<exclude>` elements inside both `<cloud-backup>` and `<device-transfer>` sections.

### Reachable trigger
Pass any of the following to `verify_android_backup_exclusion`:
1. `"<!-- <exclude domain=\"file\" path=\"exact_secrets\"/> -->"` (commented out).
2. `"<include domain=\"file\" path=\"exact_secrets\"/><exclude domain=\"database\" path=\"other\"/>"` (mismatched tag attributes).
3. XML that excludes `exact_secrets` only inside `<cloud-backup>` while omitting `<device-transfer>`.

### Actual vs. expected
- **Actual:** All three configurations return `Ok(())`, allowing builds that leak secret files into Android cloud backup or device transfer (violating LLP 1198 D2).
- **Expected:** Strip XML comments and parse element structure so `verify_android_backup_exclusion` succeeds only when active `<exclude domain="file" path="exact_secrets"/>` rules exist for both `<cloud-backup>` and `<device-transfer>` (or full-backup rules as required).
