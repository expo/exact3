# iOS `exact-apple-tool build simulator` succeeds silently then launches to a blank white screen when `engine/core` refuses the plan (same P0 root cause as Android & `exact test`)

**Status:** Closed
**Systems:** `engine/core`, `engine/core-layout`, `engine/core-plan`, `engine/core-link`, `apple/tool`, `android/hybrid`, `exact test`
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Admitted `rem` lengths, form control metrics, computed inherited styles above controls, fixed Forma tokens, textarea `rows`, and implied `-exact-separator` on `<hr>` for iOS literal colours; updated `apple/tool/src/build.rs` to call `exact_core_link::admit_ios` (which enforces `require_supported()` under `StyleColumn::Ios` + `literal_colours`) at build time (P13).
**Severity:** P0

### Summary
All 9 iOS simulator builds that passed UIKit style admission (`01`–`08`, `10`; `09-weather-dash` failed at build time due to inline SVG) built `.app` bundles with `verdict: pass`, installed, and launched on iPhone 17 Pro Simulator to a **completely blank white screen**!
Launching with `xcrun simctl launch --console-pty` reveals:
```
Exact refused: Error Domain=implement missing format-7 constructs: {"layout.control-metrics": 1, "style-binding.control-inheritance": 5, "theme.contextual": 1, "value.style.height": 1, "value.style.max_width": 1, "value.style.width": 1} Code=1 "(null)"
```
This is the **exact same `engine/core-plan` admission refusal** that crashes all 10 Android APKs on launch and breaks `exact test`.

### Root causes & required fixes
1. **`rem` lengths (`value.style.width/height/max_width/min_width`):** `engine/core/src/style_ir/literal.rs` parses `px`, `%`, and `em` (for font-size), and completely rejects `rem` — even though `exact check` (`lower-text-px-width`) actively instructs authors to replace `px` with `rem`!
2. **`layout.control-metrics`:** `engine/core-plan/src/lib.rs:1003` refuses every `Control` that isn't a `button` or `progress` (`<select>`, `<input type="range">`, `<input type="checkbox">`) unless `links.property_mask & CONTROLS != 0`.
3. **`style-binding.control-inheritance`:** `engine/core-plan/src/lib.rs:915` refuses dynamic `color` / `font-weight` / `text-align` / etc. on controls when `plain_button_colour` is false (e.g., any button whose `color` or `background-color` depends on state, like active tab pills!).
4. **`theme.contextual`:** Forma `light-dark(...)` theme tokens are refused when `theme::contextual(links)` is false.
5. **P13 build-time check:** Both `exact-apple-tool build` and `android/hybrid/build.sh` (`verify-hybrid`) must run plan admission at build time so no unadmitted plan can ever produce a blank-screen iOS `.app` or crash-on-launch Android `.apk`.
