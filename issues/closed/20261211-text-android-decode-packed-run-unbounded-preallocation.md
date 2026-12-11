# `text/android`: `decode_packed_run` passes untrusted wire `face_count` and `glyph_count` into `Vec::with_capacity` before bounds-checking

**Status:** Closed
**Systems:** text (`text/android/src/lib.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Bounded `face_count` (`<= remaining / 2`) and `glyph_count` (`<= remaining / 22`) before calling `Vec::with_capacity`, converted wire counts with `usize::try_from`, and used `checked_add` for every slice read in `decode_packed_run`, covered by `decode_packed_run_rejects_unbounded_counts_and_truncated_buffers_without_allocating`.
**Severity:** P2
**Related:** LLP 1184 (trust boundaries, unbounded allocation before validation)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`exact_text_android::decode_packed_run(bytes: &[u8]) -> Option<HostShapedRun>` (`text/android/src/lib.rs:738-747`) reads untrusted `u32` `face_count` and `glyph_count` fields from the wire buffer and passes them directly to `Vec::with_capacity(...)` before verifying that enough bytes remain in `bytes`. Additionally, `bytes.get(at..at + len)` at line 742 performs unchecked `at + len`, which can overflow `usize` on 32-bit Android or `wasm32`.

### Reachable trigger
Call `exact_text_android::decode_packed_run(&[0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF])` (or an 12-byte buffer setting `glyph_count = u32::MAX`).

### Actual vs. expected
- **Actual:** Process aborts immediately with `memory allocation of 103079215080 bytes failed` (exit 134, ~103 GiB for `face_count` or ~200 GiB for `glyph_count`) on an 8-12 byte malformed input.
- **Expected:** Validate `count <= remaining_bytes / min_entry_wire_bytes` (and use `at.checked_add(len)`) before allocating, returning `None` on truncated or malformed inputs.
