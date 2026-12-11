# `canvas`: `Path2d::new_with_path_string` and `recorder.js` inject `NaN`/`Inf` into recordings on large relative coordinates and arc radii

**Status:** Closed
**Systems:** canvas (`canvas/src/path2d.rs`, `canvas/recorder.js`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Eliminated `rx^2 * ry^2` overflow in `svg_arc` / `svgArc` using normalized ratios `x1 / rx` and `y1 / ry`, fell back to a line when `den` or `co` degenerates on extreme radii, and checked finiteness of all relative offsets, reflections, and generated arc segments in both `canvas/src/path2d.rs` and `canvas/recorder.js` (stopping on non-finite coordinates per SVG 2 §9.5.4), covered by `svg_data_large_radii_and_overflowing_arithmetic_never_emit_non_finite` and the matching Bun test in `canvas/tests/recorder.test.mjs`.
**Severity:** P2
**Related:** LLP 1184 (NaN/Inf arithmetic, copy-paste drift)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`canvas/src/path2d.rs:546-548` (`svg_arc`) computes `rx * rx * ry * ry`, overflowing `f64` to `Inf`/`NaN` for large finite radii, and `svg` (`path2d.rs:609,628,633,648,663`) computes relative `base + x` and reflection `2.0 * cur - c` without checking finiteness. Sibling `canvas/recorder.js:746-795` (`svgArc`, `svgPath`) carries the same unchecked arithmetic. By contrast, `svg-parse/src/path.rs:306-311` validates finiteness of every generated segment and truncates on overflow per SVG 2 §9.5.4.

### Reachable trigger
1. `let p = Path2d::new_with_path_string("M0 0 A 1e160 1e160 0 0 1 10 0"); ctx.stroke_with_path(&p);`
2. `let p = Path2d::new_with_path_string("M 1e308 0 l 1e308 0"); ctx.stroke_with_path(&p);`
3. Run `exact_canvas::list::check` or `canvas_painter::canvas_list` on the resulting recording.

### Actual vs. expected
- **Actual:** `Path2d` emits `NaN`/`Inf` path operands, causing downstream `list::check` and `canvas_list` to reject the entire drawing callback with `Malformed("PathCubicTo: non-finite operand")` or `Malformed("PathLineTo with a non-finite operand")`.
- **Expected:** Avoid `rx^2 * ry^2` overflow in `svg_arc` / `svgArc` and stop emitting segments when any coordinate becomes non-finite (matching `svg-parse/src/path.rs` and SVG 2 §9.5.4) in both Rust and JS recorders.
