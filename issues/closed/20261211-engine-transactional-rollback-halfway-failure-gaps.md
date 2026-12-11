# Transactional rollback and halfway-failure gaps across engine publication, plan hooks, layout modals, drawing, and viewport

**Status:** Closed
**Resolution:** Closed all six transactional rollback gaps: `Producer::publish_delta_with` validates and encodes before `walk_native` mutates `self.view.last`; `Session::replace_design_plan` stages `plan` and `styles` until `self.core.turn` commits; `Session::set_split_geometry` snapshots and restores `split_saved_styles` on error; `CoreLayoutDriver::reparent_modal` records `DriverUndo::RootRemoved` on leaving top-layer; `CoreDrawing::take_canvas_revision` routes `self.whole` resyncs through `CoreEngine::take_whole_revision` without dropping an active core revision; and `CoreEngine::resize_viewport_at` restores `dev.viewport` on refusal.
**Systems:** Core engine, core plan, and core layout (`engine/core-engine/src/publish.rs`, `engine/core-plan/src/state/hooks.rs`, `engine/core-plan/src/state.rs`, `engine/core-layout/src/modal.rs`, `engine/core-engine/src/drawing.rs`, `engine/core-engine/src/viewport.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (Transactional rollback, Incomplete reset, Halfway failure)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Six state transitions mutate live engine/plan/layout state before fallible operations finish without rolling those mutations back on error:
1. **`engine/core-engine/src/publish.rs:154-185` (`walk_native` `direct_native_fast`):** Calls `built.install(core, &mut numbers, last_mut, ...)` and `update_stacking_inputs` mutating `self.view.last` in place before fallible `self.view.scene.publish_delta(...)` (line 167) and before committing `self.view.numbers = numbers` (line 185).
2. **`engine/core-plan/src/state/hooks.rs:480-622` (`Session::replace_design_plan`):** Overwrites `self.plan = plan` and `self.styles = ...` before fallible lowering (lines 557, 587), evaluation (line 564), and `self.core.turn(...)` (line 614) with no rollback.
3. **`engine/core-plan/src/state.rs:376-399` (`Session::set_split_geometry`):** Restores `state.split_geometry` on `self.core.turn` error, but does not snapshot/restore `state.split_saved_styles` mutated in place by `apply_column_styles` (unlike `set_modal_container_bounds`, `settlement.rs`, `resize_sample_using`, and `resize_env_sample`).
4. **`engine/core-layout/src/modal.rs:249-261` (`CoreLayoutDriver::reparent_modal`):** Leaving top-layer calls `self.roots.retain(|&r| r != id)` without pushing a `DriverUndo` entry (unlike `modal.rs:243-248` and `unmount.rs:36-39`).
5. **`engine/core-engine/src/drawing.rs:734-753` (`CoreDrawing::take_canvas_revision`):** When `refuse_canvas` on a drawing-only revision sets `self.whole = true` and a core scene change also arrives, `take_canvas_revision` runs both `project_tables()` (`whole`, without `walk_native` native overlays/composition text) and `self.core.take_revision()` (`core`), then drops `core` via `whole.or(core)` while retaining `scene_ack` for `core`.
6. **`engine/core-engine/src/viewport.rs:193-200, 233-242` (`CoreEngine::resize_viewport_at`):** Mutates `dev.viewport = viewport` before `session.resize_sample*` without rolling it back on refusal (unlike `resize_with_sample` at `viewport.rs:346, 384-386`).

### Reachable trigger
Trigger a fallible step in any of the six paths:
- `publish_delta` returning `Err` (e.g. UTF-8/table exceeds `u32` or `walked.apply` refuses) during `walk_native`;
- `replace_design_plan` failing during lowering, evaluation, or `core.turn`;
- `set_split_geometry` failing inside `core.turn`;
- `reparent_modal` leaving top-layer followed by layout `rollback()`;
- `refuse_canvas` followed by a simultaneous core scene change before `take_canvas_revision`;
- `resize_viewport_at` encountering a refused `resize_sample*` turn.

### Actual vs. expected
- **Actual:** Live structures are left half-updated and desynchronized (`self.view.last` ahead of `self.view.numbers`/`self.view.scene`; `self.plan`/`self.styles` mismatched with `state.graph.bindings`; stale `split_saved_styles`; modal missing from `self.roots` so its layout freezes permanently; dropped core revision with retained `scene_ack` and missing native overlays; stale `dev.viewport`).
- **Expected:** Stage mutations or restore snapshots/`DriverUndo` entries on every error path, and avoid consuming/dropping a core revision when publishing a `whole` fallback in `CoreDrawing::take_canvas_revision`.
