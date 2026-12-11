# `android/hybrid` `ExactActivity` skips `fieldHost.sync()` when an `<input>` ancestor moves or is covered

**Status:** Closed
**Resolution:** Updated `ExactActivity.kt` to invoke `syncNativeFields()` whenever `scene.editableChanged || scene.editableIds.isNotEmpty()`, ensuring ancestor layout shifts, opaque overlays, and inert/opacity toggles always reposition or retire native `EditText` views while remaining O(1) when no editable nodes exist. Verified by `android/hybrid/tests/fields_1246.rs::android_field_host_source_contracts_and_line_caps_hold`.
**Systems:** android/hybrid (`ExactActivity.kt`, `Scene.kt`, `ExactFieldHost.kt`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (incomplete walks and dirty propagation; UI modality disagreement)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`ExactActivity.kt:1142-1144` gates `syncNativeFields()` behind `if (scene.editableChanged)`. In `Scene.kt:352, 549-554`, `editableChanged` is only set when `whole == true`, when an editable node is removed, or when the editable node itself appears in `rev.nodes`. When an ancestor container shifts position or becomes covered/inert without changing the `<input>`'s parent-relative `(x, y)`, `scene.editableChanged` stays `false` and `fieldHost.sync(darkMode)` is skipped.

### Reachable trigger
1. Render a collapsible banner above a container holding an `<input>` (`if showError { text "Error" }; column { input ... }`), or slide a non-dialog opaque overlay / covered route over an `<input>`, or toggle `inert=true` / `opacity=0` on an ancestor container.
2. Trigger the state change so an incremental delta updates only the banner, ancestor container, or sibling overlay without encoding the `<input>` node in `node_entries`.

### Actual vs. expected
- **Actual:** `scene.editableChanged` remains `false`, `syncNativeFields()` does not run, and the native Android `EditText` remains stranded at stale screen coordinates or stays visible and interactive on top of an opaque overlay or `inert` ancestor until the user scrolls or edits the field.
- **Expected:** Call `syncNativeFields()` on every applied delta whenever `!scene.editableIds.isEmpty() || scene.editableChanged` (matching `videoHost.sync()` at line `1146` and `dialogHost.sync(darkMode)` at line `1149`, since `ExactFieldHost.sync` already early-returns in O(1) when empty at `ExactFieldHost.kt:134`).
