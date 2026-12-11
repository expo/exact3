# `host/linux` `Frame::fitted` overflows `i32` on pill radii, `Frame::border` hides vertical dividers, and `Frame::picture` overflows `u32`

**Status:** Closed
**Systems:** host/linux (`src/frame.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Performed `fitted` corner-radius scaling in `i64` in `host/linux/src/frame.rs`, updated `Frame::border` to select top/bottom/left/right edge colors correctly when `inner.w == 0` or `inner.h == 0`, and replaced unchecked `u32` multiplications in `Frame::picture` with `checked_mul` and `usize` indexing. Added regression tests in `host/linux/tests/regressions.rs`.
**Severity:** P2
**Related:** LLP 1184 (numeric narrowing; boundaries)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`host/linux/src/frame.rs` has three arithmetic and border-painting bugs:

1. **`i32` multiplication overflow in `fitted` (`frame.rs:95-111`):** Line `106` widens the radius sum check to `i64`, but line `108` computes `rx * side / sum` in `i32`. CSS pill radii (for example `border-radius: 999999px` on a `2500px` box) overflow `i32`, panicking in debug builds or producing negative radii in release builds.
2. **Invisible vertical border-only dividers (`frame.rs:252-274`):** `Frame::border` line `264` executes `if y < inner.y || inner.is_empty()` and paints `colours[0]` (top border color, `0` transparent) across the entire box whenever `inner.w == 0`, erasing vertical dividers such as `width=1 border-left="1px solid #000"`.
3. **Unchecked `u32` multiplication in `Frame::picture` (`frame.rs:315-329`):** Lines `316, 322, 324` multiply `picture.width * picture.height` and `(y - rect.y) as u32 * picture.height` in `u32`, which can wrap and panic on out-of-bounds pixel indexing.

### Reachable trigger
1. Render a pill-rounded box (`border-radius="999999px"`) wider than ~2200 px, render a 1 px vertical divider using `border-left` with no top border, or pass large dimensions to `Frame::picture`.

### Actual vs. expected
- **Actual:** Pill boxes overflow `i32` in `fitted`, vertical border-only dividers render completely transparent, and large `Frame::picture` indices can wrap `u32`.
- **Expected:** Perform `fitted` scaling in `i64`, select the matching edge color in `Frame::border` even when `inner.w == 0` or `inner.h == 0`, and use `checked_mul` / `usize` indexing in `Frame::picture`.
