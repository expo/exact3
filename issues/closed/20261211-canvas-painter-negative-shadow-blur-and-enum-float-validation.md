# `canvas` / `canvas-painter`: Negative `Op::ShadowBlur` bypasses blur budget checks and rejects entire paint lists; enum floats admit negative/out-of-range values

**Status:** Closed
**Systems:** canvas (`canvas/src/list.rs`), canvas-painter (`canvas-painter/src/translate.rs`), gpu (`gpu/painter/src/gpu.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Rejected negative `Op::ShadowBlur` and negative, fractional, or out-of-range enum operands (`Op::Pattern`, `Op::ImageSmoothing`, `Op::Composite`, `Op::LineCap`, `Op::LineJoin`, `Op::Fill`, `Op::Clip`, `Op::FillPath`, `Op::ClipPath`, validating winding rules even on empty/singular paths) in both `canvas/src/list.rs::check` and `canvas-painter/src/translate.rs` via `choice_at`, covered by `the_check_refuses_structure_it_cannot_replay` and `negative_shadow_blur_and_bad_enum_floats_are_refused_as_malformed`.
**Severity:** P2
**Related:** LLP 1184 (trust boundaries, numeric narrowing, contract drift)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

1. **Negative `Op::ShadowBlur` (`canvas-painter/src/translate.rs:692,1289-1313`):** Unlike `LineWidth`, `MiterLimit`, and `GlobalAlpha`, `Op::ShadowBlur` accepts negative values. `shadow` checks `if sigma > 0.` before invoking `blur_samples`, then matches `0. => ..., _ => PainterCommand::Blurred { sigma }` — emitting a negative `sigma` that `exact_gpu_painter::blur_samples(...)` returns `None` for, causing `gpu/painter/src/gpu.rs:259-267` to refuse the entire paint list with `"shadow blurs exceed the painter's BLUR_SAMPLES"`.
2. **Unvalidated enum floats (`canvas/src/list.rs:403,410,445-449`, `canvas-painter/src/translate.rs:656,688`):** `list::check` lacks `< 0.0` and fractional checks and permits `2.0` on `Fill`/`Clip`/`FillPath`/`ClipPath` (whose valid winding rules are `0..=1`); `translate` casts `r.at(2) as u32` (`Op::Pattern`) and `r.at(1) as u8` (`Op::ImageSmoothing`), silently saturating negative floats to `0`.

### Reachable trigger
1. Record `Op::ShadowBlur(-4.0)` and pass it through `exact_canvas::list::check`, `canvas_painter::canvas_list`, and `gpu/painter`.
2. Pass `Op::Pattern([2.0, 1.0, -5.0])`, `Op::ImageSmoothing([-1.0, -1.0])`, `Op::LineCap([-1.0])`, or `Op::Fill([2.0])` to `exact_canvas::list::check` / `canvas_painter::Context::translate`.

### Actual vs. expected
- **Actual:** `Op::ShadowBlur(-4.0)` passes both `list::check` and `canvas_list` emitting `PainterCommand::Blurred { sigma: -2.0, .. }` and causes `gpu/painter` to reject the frame; negative/out-of-range enum floats pass `list::check` and saturate to `0` in `translate`.
- **Expected:** Reject `Op::ShadowBlur < 0.0` as `Malformed`, and reject negative, fractional, or out-of-range enum operands in both `canvas/src/list.rs` and `canvas-painter/src/translate.rs`.
