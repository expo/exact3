# `store/web` and `store/reader`: Native `Parts::values` allocates up to 4 GiB from untrusted pointer length before checking file length or `MAX_BATCH_BYTES`

**Status:** Closed
**Systems:** store (`store/web/src/native/runs/values.rs`, `store/reader/src/native.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Enforced `p.length <= MAX_BATCH_BYTES` in `check_value_range` (`store/web/src/native/runs/values.rs`) and `0 < length <= MAX_BATCH` in `store/reader/src/native.rs`, and deferred per-extent value buffer allocation in `Parts::values` until after `self.check(files, file, Some(true))` validates the backing file length and header; added regression tests in `store/web/tests/native_parts/advice.rs` and `store/reader/src/native_part_tests.rs`.
**Severity:** P2
**Related:** LLP 1184 (trust boundaries, unbounded allocation before validation)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `store/web/src/native/runs/values.rs:210-212,232,422-442,580-593`, `Parts::values` allocates `vec![0; p.length as usize]` at lines 210-212 before `self.check(files, file, Some(true))` at line 232 verifies that the file exists and has sufficient on-disk length. Moreover, neither `check_value_range` nor sibling `store/reader/src/native.rs:1406-1416` enforces `p.length <= MAX_BATCH_BYTES` (unlike format-1 inline entries at `store/web/src/run.rs:929`).

### Reachable trigger
Call `get_many` on a native store whose root slot has a corrupted or forged `named.end = u32::MAX as u64 + 4096` and a part pointer with `p.length = u32::MAX`.

### Actual vs. expected
- **Actual:** `Parts::values` attempts a 4 GiB heap allocation before validating the backing file's actual length on disk, causing an OOM abort.
- **Expected:** Validate the backing file's length and enforce `p.length <= MAX_BATCH_BYTES` before allocating buffers, returning `Err(Refusal::CannotRecover)` on invalid pointer lengths.
