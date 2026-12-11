# `Plan::decode` hangs or stack-overflows on crafted Format-7 `component_use_frames` and `component_defs`

**Status:** Closed
**Systems:** Plan wire decoder (`plan/src/components.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Added visited-region cycle detection and a `MAX_SITE_DEPTH` step cap to both `slot_region_to_use` walks in `Plan::validate_components`, and replaced recursive `visit_dag` with an iterative 3-color DFS enforcing `MAX_COMPONENT_DEPTH` (16) before pushing child frames.
**Severity:** P1
**Related:** LLP 1184 (Trust boundaries, Self-aliasing, Cycles, Stack depth), LLP 1243.002 D1, LLP 1248

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, self-cycle hang reproduced in `<500ms` timeout probe; stack overflow verified by reading).

`validate_components` in `plan/src/components.rs` walks untrusted Format-7 component metadata without cycle detection or pre-recursion depth guards:
- `plan/src/components.rs:99-120` and `plan/src/components.rs:186-204` loop indefinitely when `slot_region_to_use` contains a cycle.
- `plan/src/components.rs:130-163` (`visit_dag`) checks `d > 16` only on unwind after unbounded recursion across `component_defs`.

### Reachable trigger
- **Infinite loop:** Pass Format-7 bytes to `Plan::decode(&bytes)` where `component_uses[0].arm = Some(A0)` and `component_use_frames[0] = { use_id: 0, slot_arm: Some(A0) }` (with rootless `When` regions `R0`/`R1`). `validate_base_semantics()` succeeds and `validate_components()` loops forever at lines 99-120 (and similarly at lines 186-204 for `component_slots`).
- **Stack overflow:** Pass Format-7 bytes with `component_def_frames` present and a linear chain of ~20,000 `component_defs` (`D0 -> D1 -> ... -> D19999`). `visit_dag` recurses 20,000 frames before checking `d > 16`.

### Actual vs. expected
- **Actual:** `Plan::decode` hangs permanently on cyclic `slot_region_to_use` input and overflows the thread stack on deep `component_defs` chains.
- **Expected:** Bound `slot_region_to_use` walks with a visited set and depth cap (`<= MAX_SITE_DEPTH`), and enforce `cur_depth >= 16` before recursing (or use iterative DFS) in `visit_dag`, returning a decode validation error on malformed plans.
