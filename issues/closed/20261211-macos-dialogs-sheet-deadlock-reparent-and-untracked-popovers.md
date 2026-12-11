# macOS `Dialogs.swift` deadlocks modal sheet dismissal, steals views back on next `apply()`, and leaves popovers untracked

**Status:** Closed
**Systems:** host/macos (`swift/Dialogs.swift`, `swift/Applier.swift`, `swift/Controls.swift`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Decoupled sheet and alert dismissal from the serialized `beginSheet` completion token via `MacSheetTransitions.performImmediate`, tracked open popovers and `NSAlert` windows in `MacDialogHost` with `MacPopoverHost` close callbacks, enforced `spec.closedBy == 0` in `requestCloseDialog`, skipped reparenting externally hosted dialogs in `Applier.swift`, and extended `SceneBoxView.enclosingSessionView()` to locate `SessionView` from sheet and popover windows.
**Severity:** P0
**Related:** LLP 1184 (deadlocks; UI modality disagreement; incomplete state tracking), LLP 1252 Slice 2

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`host/macos/swift/Dialogs.swift` has five defects breaking modal sheets, alerts, and popovers:

1. **FIFO self-deadlock on sheet dismissal (`Dialogs.swift:12-33, 203-212, 241-244`):** `showDialog` enqueues `parentWin.beginSheet(sheetWin) { _ in ...; done() }` on `MacSheetTransitions`, holding `busy = true` until the sheet finishes. `dismissDialog` enqueues `parentWin.endSheet(sheetWin)` onto the same serialized `transitions` queue, which waits behind `busy == true` forever so interactive modal sheets (`kind == 1`) can never close.
2. **Next `apply()` rips dialog views out of open sheets/popovers (`Dialogs.swift:198-202`, `Applier.swift:89-96`):** `showDialog` reparents `views[dialogId]` into `sheetWin.contentView` or `NSPopover`'s `vc.view`. On the next revision, `Applier.swift:89-96` sees `view.superview !== targetParent` and calls `targetParent.addSubview(view)`, yanking the dialog UI back into `SessionView`.
3. **Accessibility press fails inside sheets (`Controls.swift:452-467`):** `enclosingSessionView` returns `nil` once a control is reparented into `sheetWin`, breaking `accessibilityPerformPress()`.
4. **Popovers (`kind == 3`) never tracked in `openDialogIds` (`Dialogs.swift:170-262`, `Applier.swift:373-375`):** `toggle-popover` always reopens, `hide-popover`/`dismissDialog` never closes `MacPopoverHost`, and `isClosedAppDialog` sets `box.isHidden = true` on the open popover on the next revision.
5. **`closedBy == 0` and `NSAlert` sheet dismiss gaps (`Dialogs.swift:217-234, 241-262`):** `requestCloseDialog` ignores `closedBy == 0` (unlike `apple/swift/Dialogs.swift:757`), and `dismissDialog` never calls `endSheet` on an open `NSAlert` (`kind == 0`/`2`).

### Reachable trigger
1. Open a modal sheet (`kind == 1`) in a macOS app and try to dismiss it, trigger any state update while a sheet or popover is open, activate a control inside a sheet via VoiceOver, or open and toggle/dismiss a popover (`kind == 3`) or `closedby="none"` dialog.

### Actual vs. expected
- **Actual:** Sheets cannot be dismissed, subsequent revisions steal views out of sheets/popovers and hide open popovers, sheet accessibility press fails, and `closedBy == 0` / alert dismissal misbehave.
- **Expected:** Decouple `endSheet` from the `beginSheet` completion token, preserve hosted dialog/popover superviews during `Applier.apply()`, locate `SessionView` across hosted sheet windows, track popovers in `openDialogIds`, enforce `closedBy == 0`, and dismiss active `NSAlert` sheets on `dismissDialog`.
