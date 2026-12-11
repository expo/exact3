# iOS `selection.rs` ancestry walkers stop at compiled-once `component_uses`/`component_slots` boundaries

**Status:** Closed
**Resolution:** Replaced parent/arm-only walks in `apple/stamp/src/classify.rs` and `apple/tool/src/selection.rs` with shared `ancestor_nodes` and `vector_sites` helpers that traverse `component_defs`/`component_uses`, `component_use_frames.slot_arm`/`component_slots`, and conditional arms, and included `component_uses`/`component_slots` parents in `accessibility_hidden`.
**Systems:** apple/tool (`src/selection.rs`), apple/stamp (`src/classify.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (incomplete walks; compiled-once parity), LLP 1243.002 D1, D4

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`apple/tool/src/selection.rs:780-795, 1101-1135, 1295-1314, 1459-1474` and `apple/stamp/src/classify.rs:722-736` walk ancestor nodes using `region.parent` / `region.arm` without traversing across compiled-once `component_uses` and `component_slots` boundaries. Because a compiled-once component definition's root region has `region.parent == None` and `region.arm == None`, ancestry checks (`image_control_hit`, `prompt_fields`, `accessibility_hidden`, and `vector_sites`) stop before reaching enclosing elements at call sites.

### Reachable trigger
1. Compile a Contract app that places an `<image>` inside a 3x-reused compiled-once `Icon` component inside a `<button>` (confirmed by running a probe producing `component_defs=1, component_uses=3` where `ancestor_nodes` terminated at `region.parent=None, region.arm=None` without reaching `Button`), or place `aria-hidden="true"` over a `component_use`, an `<input>` inside a component/slot inside an `alertdialog`, or an `<svg>` inside a conditional arm.

### Actual vs. expected
- **Actual:** `IMAGE_CONTROL_HIT` is omitted (image intercepts button taps), `ACCESSIBILITY_HIDDEN` is omitted, `PROMPT_FIELDS` is omitted for prompt inputs inside components, and `vector_sites` misses conditional `<svg>` descendants.
- **Expected:** Traverse `component_uses` and `component_slots` call-site parents (and conditional arms for `vector_sites`) so compiled-once components have exact parity with inline expansion under LLP 1243.002 D1/D4.
