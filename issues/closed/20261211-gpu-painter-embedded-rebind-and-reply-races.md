# `gpu/painter`: Embedded `Painter` API races overwrite in-flight glyph atlases, clear live flight slots on `Refused`, and mishandle `Committed`/`DeviceLost`

**Status:** Closed
**Resolution:** Rebound `GlyphAtlasCache` shelf `last_submission` stamps (and `self.retiring`) inside `Painter::rebind_external_submission` (`gpu/painter/src/glyph.rs`, `gpu/painter/src/gpu.rs`), matched `reply.submission` precisely for `Committed`, `Refused`, and `making` rollback in `Painter::observe_embedded_replies` (preserving live sibling flight slots), reset `pipelines`/`scratch`/`glyph_ready`/`blur_ready`/`trimming` on `DeviceLost`, and cleared `self.other` in `reset_for_generation`. Verified by `gpu/painter/src/gpu_tests.rs::embedded_rebind_preserves_in_flight_glyph_atlas_and_matches_reply_submissions`.
**Systems:** gpu (`gpu/painter/src/gpu.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (cross-boundary lifetime, CPU/GPU races, out of order, incomplete reset)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Four state-tracking races corrupt embedded `Painter` submissions in `gpu/painter/src/gpu.rs:718-727,994-1115`:

1. **In-flight glyph atlas overwrite (`gpu.rs:994-1025`, verified by running):** `encode_step` stamps `GlyphAtlasCache` shelves with `next_id.0`. `rebind_external_submission(old_id, new_id, ...)` updates `self.slots` to `new_id` without rewriting `Shelf.last_submission` in `self.glyph_cache` (which stays `old_id`). The next `encode_step` passes `in_flight = [new_id]`; `ShelfAtlas::insert` sees `old_id` absent from `in_flight` and evicts/overwrites atlas texels still being read by the GPU.
2. **Flight-slot clear on `Refused` (`gpu.rs:1073-1089`, verified by reading):** `self.slots = [None; 2]` clears both flight slots even when the other slot holds a committed submission still executing on the GPU, and `self.making.pop()` pops LIFO without matching `reply.submission`.
3. **Premature `Committed` (`gpu.rs:1060-1072`, verified by running):** Any `ReplyBody::Committed` (even for an unrelated earlier host submission ID) unconditionally clears `self.creating`, `self.making`, and `self.retiring` (`self.resources = None; self.base += HANDLE_STRIDE`).
4. **Incomplete `DeviceLost` reset (`gpu.rs:718-727,1033-1043,1101-1115`, verified by reading):** `DeviceLost` leaves `pipelines`, `scratch`, `glyph_ready`, `blur_ready`, and `trimming` set, and `reset_for_generation` omits `self.other`.

### Reachable trigger
1. Run `encode_step` (254x254 glyph `gid = 1`) -> `rebind_external_submission(1, 99)` -> `observe_embedded_replies([Committed(99)])` (before `Readback`) -> `encode_step(gid = 2)`.
2. Run `observe_embedded_replies([Committed(500)])` for an unrelated host submission ID while `id1` is still creating.

### Actual vs. expected
- **Actual:** Step 1 emits `Command::WriteTexture` overwriting the still-in-flight glyph atlas; step 2 flips `can_encode()` to `true` before `id1` commits; `Refused` drops the other in-flight slot; `DeviceLost` leaves stale flags/state.
- **Expected:** Rebind `Shelf.last_submission` entries on `rebind_external_submission`; match `reply.submission` precisely for `Committed`/`Refused`/`making`; reset all painter state fields on `DeviceLost` and `reset_for_generation`.
