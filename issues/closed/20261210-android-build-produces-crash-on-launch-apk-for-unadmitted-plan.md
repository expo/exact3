# All 10 dogfood apps crash on launch on Android (`engine/core` rejects `rem` lengths, `select`/`range` `layout.control-metrics`, and `style-binding.control-inheritance`) while `android/hybrid/build.sh` succeeds silently

**Status:** Closed
**Systems:** `engine/core-plan`, `engine/core`, `engine/core-layout`, `engine/core-link`, `android/hybrid/build.sh`, `exact test`
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Admitted `rem` lengths, `-exact-hairline`, form control leaves sized from schema metrics (`Checkbox`, `Switch`, `Select`, `Range`, `File`, `Date`, `Time`, `DateTimeLocal`), computed inherited text styles above controls (#311), fixed Forma colour/length/number theme tokens, textarea `rows=` sizing, and inline SVG shapes (`SvgLine`/`SvgRect`/`SvgEllipse`/`SvgGroup`/`SvgPolygon`/`SvgPolyline` + `x1`/`y1`/`x2`/`y2`/`rx`/`ry`/`x`/`y`), plus fail-closed build-time plan admission in `android/hybrid/build.sh` (P13).
**Severity:** P0

### Summary
Every single one of the 10 dogfood apps (`01-habit-tracker` through `10-tip-splitter`) passes `exact check --strict`, builds cleanly for `--static-web`, and builds+verifies with exit 0 via `./android/hybrid/build.sh` (`verify-hybrid` passes!).
Yet **10 out of 10 crash immediately on launch on Android (`exact-37`)** with `java.lang.IllegalStateException: the session refused the plan: implement missing format-7 constructs: ...` (and fail `exact test` with the exact same error!).

### Exact breakdown of blocking constructs across the 10 apps
| Missing `engine/core` construct | Apps blocked | Why authors write it |
|---|---|---|
| `value.style.max_width` / `min_width` / `width` / `height` (`rem` lengths!) | **10 / 10** | `exact check` (`lower-text-px-width`) actively tells authors to replace `px` with `rem`! |
| `layout.control-metrics` (`<select>`, `<input type="range">`) | **8 / 10** | Standard Contract form controls documented in `web/AUTHORING.md` |
| `style-binding.control-inheritance` (dynamic `color`/`background-color` on `<button>`) | **8 / 10** | Any tab pill, active state button, or toggle chip |
| `theme.contextual` (Forma `light-dark(...)` tokens) | **2 / 10** | `exact check` (`lower-colour-one-scheme`) tells authors to use `light-dark(...)` in `app.forma` |
| `value.prop.rows`, `value.style.border_width_top`, `node.Head`, `SvgLine`/`SvgRect` | **3 / 10** | `<textarea rows=...>`, `<hr>`, `<head>`, inline `<svg>` |

### Two compounding P0 defects
1. **P13 violation in Android build:** `./android/hybrid/build.sh` and `exact-android-tool verify-hybrid` package and sign a `.apk` that is 100% guaranteed to crash on startup on `Native.create`, instead of failing the build with the admission refusal!
2. **Compiler vs. `engine/core` contradiction:** `exact check --strict` actively *pushes* authors into `rem` widths (`lower-text-px-width`) and `light-dark(...)` Forma tokens (`lower-colour-one-scheme`), and then `engine/core` (used by Android, iOS, and `exact test`) immediately crashes on those exact constructs!

### Suggested fix
1. Make `engine/core-plan` admit and support:
   - `rem` lengths on `width`, `height`, `min_width`, `max_width`, `min_height`, `max_height` (resolving against root font size, just as `em`/px do).
   - `layout.control-metrics` for `<select>`, `<input type="range">`, `<input type="checkbox">` (giving the layout driver measured leaf metrics from the schema).
   - `style-binding.control-inheritance` (dynamic style bindings on controls like `button`).
   - `theme.contextual` (`light-dark(...)` Forma theme tokens).
2. Add build-time plan admission verification to `exact-android-tool verify-hybrid` (or `android/hybrid/build.sh`) so no unadmitted plan can ever produce a signed APK.
