# `game/foresight`: Unchecked arithmetic overflows panic on `wasm32` in playable-PNG decoders for untrusted inputs

**Status:** Closed
**Systems:** game (`game/foresight/src/moment.rs`, `game/Cargo.toml`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Replaced unchecked `at + 12 + len`, `at + 8 + len`, and `34 + save_len` additions in `decode_envelope`, `inject_moment_into_png`, and `decode_playable_png` with `checked_add` returning `Err(MomentRefusal::TruncatedChunk)`, with regression test `refuses_overflowing_chunk_and_envelope_lengths_without_panicking` in `game/foresight/src/moment.rs`.
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, numeric narrowing)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Because `game/Cargo.toml:89` enables `overflow-checks = true` in release profiles and `wasm32` has 32-bit `usize`, three unchecked additions on untrusted PNG/envelope lengths in `game/foresight/src/moment.rs:111,191,234` (`at + 12 + len` and `34 + save_len`) panic instead of returning `Err(MomentRefusal::TruncatedChunk)`.

### Reachable trigger
On `wasm32`, pass a 20-byte PNG with chunk length `u32::MAX - 7` to `decode_playable_png` or `inject_moment_into_png`, or pass a 34-byte valid-CRC `exAc` chunk with `save_len = u32::MAX` to `decode_envelope`.

### Actual vs. expected
- **Actual:** Panics in release builds with `attempt to add with overflow`.
- **Expected:** Compute chunk and envelope offsets with `checked_add` and return `Err(MomentRefusal::TruncatedChunk)` on overflow or out-of-bounds lengths.
