# `game/music`: `StreamQueue::render_add` evicts future buffered blocks on underrun and wipes queue at `loop_start_block`; `EXM1` truncates `block_count` and overflows on `wasm32`

**Status:** Closed
**Systems:** game (`game/music/src/stream.rs`, `game/music/src/codec.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Guarded `StreamQueue::render_add` slot pops so future blocks are never evicted on underrun or loop wrap and distinguished pre-wrap stale blocks from future blocks at `loop_start_block`; switched `EXM1` `block_count` conversion to `u32::try_from` and `Exm1Header::block_slice` to checked arithmetic.
**Severity:** P1
**Related:** LLP 1184 (boundaries, ring wrap and eviction, numeric narrowing)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Three audio-streaming and codec bugs exist in `game/music`:

1. **Cascading future-block eviction on underrun (`stream.rs:193-209`, verified by running):** When `cursor_frame = 2047` (`wanted_block = 1` missing) and the queue holds `[block 2, block 3]`, `render_add(2, ...)` hits line 204 (`offset + 1 >= BLOCK_FRAMES && self.len > 0` without checking `slots[head].block_index == wanted_block`) and pops `block 2` right before advancing to frame 2048 (`wanted_block = 2`), causing cascading underruns across all buffered blocks. The same unchecked pop happens at loop wrap (`stream.rs:193-200`).
2. **Full queue wipe at `loop_start_block` (`stream.rs:163-170`, verified by running):** When `cursor_frame = 0` (`wanted_block = 0 == loop_start_block`) and the queue holds `[block 1, block 2]`, line 168 (`wanted_block == loop_start_block && head_idx > wanted_block`) misclassifies every future block as stale and drops the entire queue.
3. **`EXM1` `u64 -> u32` truncation & `wasm32` overflow (`codec.rs:77-78,192,293`, verified by running/reading):** `parse_exm1_header` (`codec.rs:293`) casts `total_frames.div_ceil(1024) as u32` without `u32::try_from`, truncating `total_frames = 1u64 << 42` to `block_count = 0`. `block_slice` (`codec.rs:77-78`) computes `EXM1_HEADER_BYTES + (index as usize) * stride` unchecked, panicking on `wasm32` under `overflow-checks = true`.

### Reachable trigger
1. Queue `[block 2, block 3]` with `cursor_frame = 2047` (`wanted_block = 1`) and call `render_add(2, ...)`.
2. Queue `[block 1, block 2]` with `cursor_frame = 0` (`loop_start_block = 0`) and call `render_add`.
3. Call `parse_exm1_header` with `total_frames = 1u64 << 42`, or call `block_slice` with large `index` on `wasm32`.

### Actual vs. expected
- **Actual:** (1) `block 2` is popped leaving `buffered_blocks = 1`, `underruns = 2`, `frame1_sample = [0.0, 0.0]`; (2) `buffered_blocks` drops to `0`; (3) `parse_exm1_header` succeeds with `block_count = 0` and `block_slice` overflows on `wasm32`.
- **Expected:** Only pop `slots[head]` when `slots[head].block_index == wanted_block`; distinguish wrapped pre-loop blocks from future blocks at `loop_start_block`; use `u32::try_from` in `parse_exm1_header` and checked arithmetic in `block_slice`.
