# `gpu/painter`: Multi-stripe `BlurRect` (`width > 1024 px`) copies left halo from already-blurred canvas, creating a vertical seam every 1024 px

**Status:** Closed
**Resolution:** Added a `BLUR_STRIPE_HALO` (`32 x 1152`, 144 KiB) texture in `gpu/painter/src/{gpu_blur,resources,encode}.rs` so vertical stripes wider than `BLUR_ROW_HALO_W = 1024` save the unblurred right `r` columns of stripe `k - 1` (lagged by `r` rows per tile row so multi-stripe reads never alias) before overwriting the canvas and assemble stripe `k`'s left halo from `HaloSource::StripeHalo`. Verified by `gpu/painter/src/gpu_blur.rs::tests::multi_stripe_blur_halo_assembly_has_zero_seam_contamination`.
**Systems:** gpu (`gpu/painter/src/gpu_blur.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (mutation after handoff, CPU/GPU ordering)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `gpu/painter/src/gpu_blur.rs:256-282,330-379`, when `PainterCommand::BlurRect` is wider than `BLUR_ROW_HALO_W = 1024`, `plan_tiles` invokes `plan_stripe` for Stripe 0 (`[0..1024)`), which writes blurred output back onto canvas columns `[1024 - r .. 1024)`. Stripe 1 (`[1024..width)`) then starts with `col_idx = 0`, causing `assemble` to read its left `r`-pixel halo from `HaloSource::Canvas` — which now contains Stripe 0's already-blurred pixels instead of the preserved original unblurred canvas. Existing unit tests only cover a 200x180 canvas and never cross the 1024 px stripe boundary.

### Reachable trigger
Issue a `PainterCommand::BlurRect` with `width > 1024` (for example `width: 1200` on a 1280x720 or 1920x1080 canvas).

### Actual vs. expected
- **Actual:** Every vertical stripe boundary `x = x0 + 1024 * k` (`k >= 1`) samples an already-blurred left halo, producing a visible double-blurred vertical seam.
- **Expected:** Preserve the unblurred right-edge halo of stripe `k - 1` before overwriting the canvas (or read from an unblurred source copy) so stripes compose seamlessly across 1024 px boundaries.
