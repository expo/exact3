# `@exact/clipboard` Rust FFI overflows `usize` across C ABI/JNI on 32-bit targets in `sanitize_png` and leaves `*out` uninitialized on `NullArgument`

**Status:** Closed
**Systems:** modules/packages (`modules/packages/clipboard/src/sanitize.rs`, `modules/packages/clipboard/src/ffi.rs`, `modules/packages/clipboard/swift/include/exact_clipboard.h`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Checked remaining chunk bytes and used checked addition before computing `data_end` in `clipboard/src/sanitize.rs`, and initialized non-null `*out = ExactClipboardBuffer::EMPTY` immediately on entry in `clipboard/src/ffi.rs` before validating `input`/`len`.
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, numeric narrowing, FFI contract), LLP 1172.008.000 §3.7

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Two FFI safety bugs exist in `@exact/clipboard`:

1. **32-bit integer overflow panic across FFI (`src/sanitize.rs:133-138`, reached via `src/ffi.rs:161,247`):** Line 135 computes `let data_end = pos + 8 + len;` before line 136 checks `if len > bytes.len() - pos - 12`. On 32-bit targets (`armeabi-v7a`, `x86`, `wasm32`), `len = 0xFFFF_FFFF` overflows `usize` and panics across `extern "C"` / `extern "system"`, aborting the host process. Sibling `web/clipboard.mjs:270-274` checks bounds before adding.
2. **Uninitialized `*out` on `NullArgument` (`src/ffi.rs:119-121` vs `swift/include/exact_clipboard.h:3`):** When called with non-null `out`, `input == null`, and `len != 0`, `exact_clipboard_sanitize_{html,png}` returns `NullArgument` without writing `ExactClipboardBuffer::EMPTY` to `*out`, violating the C header contract and risking UB or double-free if a caller executes `defer { exact_clipboard_buffer_free(&out) }`.

### Reachable trigger
1. Pass a 20-byte PNG containing a chunk with declared length `0xFFFF_FFFF` to `exact_clipboard_sanitize_png` on 32-bit Android or `wasm32`.
2. Call `exact_clipboard_sanitize_html` or `exact_clipboard_sanitize_png` with non-null `out`, `input == null`, and `len != 0`.

### Actual vs. expected
- **Actual:** `sanitize_png` panics across the FFI boundary (process abort) on 32-bit targets; `NullArgument` leaves `*out` untouched.
- **Expected:** Check remaining byte bounds with checked arithmetic before computing `data_end`, and always initialize non-null `*out = ExactClipboardBuffer::EMPTY` immediately on entry before validating `input`/`len`.
