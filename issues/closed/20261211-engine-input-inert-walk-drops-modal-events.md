# `Event::Press` and `Event::Text` inert check drops input inside an open modal nested under an `inert=true` ancestor

**Status:** Closed
**Resolution:** Added modal-boundary-aware `slot_inert` and `slot_disabled` checks in `engine/core-engine/src/state.rs` (matching `Snapshot::inert`), updated `Event::Press`/`Event::Text` dispatch in `engine/core-engine/src/input.rs` to stop ancestor inert walks at active modal boundaries while enforcing `Disabled`, and routed native `Focus`/`Blur`/gesture/callback dispatch through `live_native_slot` with consistent inert/disabled guards.
**Systems:** Core engine input dispatch (`engine/core-engine/src/input.rs`, `scene/src/read.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (UI modality disagreement)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`engine/core-engine/src/input.rs:318-331` checks `PropId::Inert` across all ancestors of the target node without stopping at the active modal boundary. This disagrees with `Snapshot::inert` and `Snapshot::accepts_target` (`scene/src/read.rs:18-27, 223-232`), where an open modal sheet escapes authored ancestor inertness.

Sibling asymmetries in `input.rs`: uncaptured direct `Event::Press`/`Event::Text` (`input.rs:313-365`) omits `PropId::Disabled` checks, and uncaptured `Event::Native` `Focus`/`Blur`/gesture events (`input.rs:443-502`) bypass both `Disabled` and `Inert`.

### Reachable trigger
1. Author a container carrying `inert=(top(nav).name == "sheet")` that hosts a `modal` sheet containing button `sheet_btn`.
2. Open the modal sheet so `top(nav).name == "sheet"`.
3. Post `Event::Shown { input: Event::Press { node: sheet_btn }, .. }`.

### Actual vs. expected
- **Actual:** `snap.inert(sheet_btn) == false` and `snap.accepts_target(&target) == true`, so `CoreEngine::run` passes `displayed(..., accepts_target)` (`engine/core-engine/src/lib.rs:882`), but `input.rs:318-331` walks past the modal boundary into the `inert=true` ancestor and returns `Verdict::Dropped`.
- **Expected:** Stop the ancestor `PropId::Inert` walk at active modal escape boundaries (matching `Snapshot::inert`), and apply consistent `Inert`/`Disabled` checks across direct and native input paths.
