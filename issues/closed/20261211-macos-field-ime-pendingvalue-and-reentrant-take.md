# macOS `Field.swift` IME `pendingValue` no-ops on blur and clobbers later text; `SessionView.take()` re-enters before `acknowledge` and never retries refusal

**Status:** Closed
**Systems:** host/macos (`swift/Field.swift`, `swift/SessionView.swift`, `swift/Applier.swift`, `swift/Input.swift`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Checked `isComposing`/`hasMarkedText()` before updating `lastAuthoredValue` in `applyControlledValue`, cleared stale `pendingValue` on live edits and non-composing updates, enforced `fieldPolicy` editability and `fieldChange`-only commit-on-blur semantics across single-line/secure/multiline fields, cleared `placeholderAttributedString` even when placeholder text is unchanged, moved `updatePointerTarget` out of `Applier.apply` to run after `exact_session_acknowledge` in `SessionView.take()`, and retried `take()` when `exact_session_refuse` accepts a refused incremental delta.
**Severity:** P1
**Related:** LLP 1184 (implicit state machines; out of order; re-entrancy), LLP 1252 D3, LLP 1172.005

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`host/macos/swift/Field.swift` and `SessionView.swift` have two state-machine bugs:

1. **IME `pendingValue` double defect (`Field.swift:87-108, 138-171, 241-290, 335-343`):** `applyControlledValue(X)` writes `lastAuthoredValue = X` *before* checking `if isComposing { pendingValue = X; return }`. On blur, `applyControlledValue(pending)` hits `guard value != lastAuthoredValue else { return }` and always no-ops. Conversely, if composition commits while focused (`controlTextDidChange`), `pendingValue` is never cleared, so a much later blur applies stale `pendingValue` and overwrites the user's newer text. `Field.swift` also ignores `fieldPolicy`/`fieldChange`-only flags, and `SceneTextField.applyPlaceholder` skips clearing attributed placeholder color when placeholder text is unchanged.
2. **Re-entrant `take()` before `acknowledge` and missing refusal retry (`SessionView.swift:200-233`, `Applier.swift:131-133`, `Input.swift:74, 82`):** Inside `SessionView.take()`, `apply()` calls `updatePointerTarget` -> `postAppNativeEvent` -> `take()` *before* the outer `take()` executes `exact_session_acknowledge`, causing the hover revision to be dropped under the one-in-flight rule. On `catch`, `exact_session_refuse` never retries `take()` to fetch the recovery whole snapshot (unlike iOS `apple/swift/ApplierTake.swift:161`).

### Reachable trigger
1. Receive a controlled field update `X` during CJK/dead-key IME composition on macOS, then either blur immediately or commit composition, type newer text, and blur later.
2. Apply a layout change moving a hoverable element under the cursor (triggering `updatePointerTarget` inside `apply()`), or trigger a decode/apply failure hitting `exact_session_refuse`.

### Actual vs. expected
- **Actual:** Deferred controlled values either fail to apply on blur or overwrite newer user input later; re-entrant `take()` drops hover revisions; refused revisions never fetch recovery snapshots.
- **Expected:** Update `lastAuthoredValue` only when actually applied, clear `pendingValue` when composition commits or a newer value arrives, run `updatePointerTarget` after `exact_session_acknowledge`, and retry `take()` after `exact_session_refuse`.
