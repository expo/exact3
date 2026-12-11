# UIKit does not present `Select` (or `Checkbox`/`Radio`/`Switch`/`Range`/`Date`/`Time`) even though `engine/core` and `exact-apple-tool build` now admit them

**Status:** Closed
**Resolution:** Presented `Select` natively on UIKit via opt-in `apple/swift/Select.swift` (`SceneSelect` pop-up `UIButton` with `UIMenu`, `0 B` when unused under `P9`), published `Select`/`Option` values in `engine/core-engine/src/publication.rs`, marked `Select`/`combobox` presented in `scene/tables/scene.json` (`uikit_catalogue: "native"`), made `apple/tool/src/selection.rs::native` subtype-aware for `Control:<subtype>`, and added `uikit_refusal` entries for remaining unpresented form controls (`Checkbox`, `Switch`, `Radio`, `Range`, `File`, `Date`, `Time`, `DateTimeLocal`) so `exact-apple-tool build` fails closed at build time (`P13`). Verified by `select_is_admitted_and_unpresented_form_controls_are_refused_at_build_time`.
**Systems:** scene (`tables/scene.json`), apple/swift (UIKit control presentation), apple/tool (`selection.rs`, `build.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1190 (`320fe99fc`, `6b7ef9f8e`)

Verification: verified by running at `f7adcab36`.

After `320fe99fc` admitted schema-metric form controls in `engine/core-plan` and `6b7ef9f8e` allowed `<option>` children inside `LayoutKind::Select`, any iOS Contract app containing `<select>` (such as a storefront sort picker or settings default-region picker) now compiles and links cleanly through `exact-apple-tool build simulator` (`verdict: "pass"`).

However, in `scene/tables/scene.json` (lines 1101–1160), `Select`, `Checkbox`, `Switch`, `Radio`, `Range`, `File`, `Date`, `Time`, and `DateTimeLocal` all have `"presented": []` (without `"uikit"`) and no `"uikit_refusal"` entry (`apple/tool/src/selection.rs:942-955` only checks `uikit_refusal`). As a result, `exact-apple-tool build` produces a `.app` bundle that launches and then immediately refuses at runtime inside `scene/src/revision.rs:174`:

```
Exact refused: Error Domain=uikit does not present Select (node 18); see scene/tables/scene.json Code=1 "(null)"
```

The refusal renders an error string over a blank screen instead of the app UI.

### Reachable trigger
1. Author an iOS `.contract` app with a `<select>` element (e.g. `select value=sort change=setSort aria-label="Sort":` with `option` children).
2. Run `exact-apple-tool build simulator --app <app>/app.contract` — succeeds with exit 0.
3. Install and launch the `.app` on iOS Simulator.

### Actual vs. expected
- **Actual:** Build succeeds silently (`P13` gap), then the iOS app fails at runtime with `uikit does not present Select (node N); see scene/tables/scene.json`, showing only the refusal message.
- **Expected:**
  1. Present `Select` natively on UIKit (e.g., `UIButton` with `showsMenuAsPrimaryAction = true` / `UIMenu` built from child `<option>` rows, plus `UISwitch`/`UISlider`/date picker for the other form controls) and add `"uikit"` to `"presented"` in `scene/tables/scene.json`.
  2. For any `Kind` not yet in `"presented"` for `"uikit"`, enforce `P13` fail-closed refusal at `exact-apple-tool build` time (`apple/tool/src/selection.rs::kind_refusals`) so an app can never build with `verdict: "pass"` and then refuse its first frame on launch.
