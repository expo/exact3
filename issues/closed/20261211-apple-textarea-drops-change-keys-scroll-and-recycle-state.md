# iOS `SceneTextArea` drops `change` with `input`, ignores hardware `FieldKeys`, suffers `UIScrollView` corruption, and leaks recycled state

**Status:** Closed
**Resolution:** Generalized `FieldCompletion` and `KeyWindow`/`FieldKeys` onto `any TextInputView`, wired `SceneTextArea` through `fieldCompletion` and `KeyWindow.editing`, excluded `UITextView` from `scrollAncestor`, `refresh`, `locateScrollInset`, and `applyScrollInsets`, wired `applyTextAreaGate` in `NativeAppearance`, and added `textInputResetRecycled` clearing placeholder, `editingActive`, `isEditable`, and `contentOffset`.
**Systems:** apple/swift (`TextArea.swift`, `Field.swift`, `FieldCompletion.swift`, `FieldKeys.swift`, `ApplierApply.swift`, `NativeAppearance.swift`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (incomplete subclass checks; incomplete reset; asymmetric pairs), LLP 1245.000 S2, RULES.md P11

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`SceneTextArea` (`UITextView` subclass in `apple/swift/TextArea.swift:10-138`) has four parity and lifecycle defects relative to `UITextField`:

1. **`change` dropped when combined with `input` (`Field.swift:205-245, 297-314`, `FieldCompletion.swift:71`):** `FieldCompletion` only overloads `UITextField` and `beginTextInputChange` skips when `fieldInput != 0`, so `<textarea input=onInput change=onChange>` never fires `change` on blur.
2. **Corrupted by `is UIScrollView` checks (`ApplierApply.swift:209, 462, 552, 589, 1043`):** `scrollAncestor` (`209`) and `locateScrollInset` (`1043`) test `is UIScrollView` without excluding `UITextView` (unlike lines `428, 429, 451, 846`), causing `refresh(scroll)` and `Viewport.swift` to overwrite `SceneTextArea.contentSize`, `contentInsetAdjustmentBehavior`, and `contentOffset`.
3. **Hardware `FieldKeys` ignored (`FieldKeys.swift:4-25`):** `KeyWindow` checks only `UITextField`, silently dropping `key` handlers on focused `<textarea>` controls.
4. **Incomplete recycle reset (`NativeAppearance.swift:56-64`, `TextArea.swift`):** `resetRecycledInput` does not clear `SceneTextArea.placeholderLabel.text`, `editingActive`, `isEditable`, or `contentOffset`.

### Reachable trigger
1. Render `<textarea input=onInput change=onChange>` and blur it; place `<textarea>` inside a layout hitting `scrollAncestor` or `locateScrollInset`; press a handled hardware key inside a focused `<textarea>`; or recycle a list row containing a `<textarea>`.

### Actual vs. expected
- **Actual:** `change` never fires, `contentSize`/`contentOffset` are corrupted by scroll helpers, hardware `key` handlers never fire, and recycled textareas retain stale placeholder, editability, and scroll offset.
- **Expected:** Support `FieldCompletion` and `FieldKeys` for `SceneTextArea`, exclude `UITextView` from `scrollAncestor` and `locateScrollInset`, and reset all `SceneTextArea` properties in `resetRecycledInput`.
