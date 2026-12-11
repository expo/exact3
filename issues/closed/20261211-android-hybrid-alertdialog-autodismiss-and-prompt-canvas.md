# `android/hybrid` `AlertDialog` auto-dismisses before Rust accepts actions, clobbers disabled destructive styling, and duplicates alert UI inside prompt canvas

**Status:** Closed
**Resolution:** Updated `android/hybrid/app/src/main/java/exact/android/dialogs/ExactDialogHost.kt` and `ExactFieldHost.kt` to pass `null` button listeners to `AlertDialog.Builder` and attach non-dismissing click listeners on `dialog.getButton(which)` after `show()` so Rust controls dismissal, render prompt alert inputs directly through `ExactFieldHost.syncPromptDialogFields` without mounting a duplicate alert `ExactCanvasView`, and style destructive buttons with `destructiveButtonColorStateList()` plus disabled alpha dimming.
**Systems:** android/hybrid (`dialogs/ExactDialogHost.kt`, `src/dialogs.rs`, `ExactCanvasView.kt`, `ExactFieldHost.kt`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P0
**Related:** LLP 1184 (UI modality disagreement; implicit state machines; mid-flight cancellation and teardown)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`ExactDialogHost.kt` has three compounding defects in native `AlertDialog` presentation and action dispatch:

1. **Premature auto-dismiss before Rust negotiation (`ExactDialogHost.kt:551-567, 583-603`, `src/dialogs.rs:758-794`):** Android `AlertDialog.Builder.setPositiveButton`/`setNegativeButton`/`setNeutralButton` dismisses the dialog as soon as `OnClickListener` returns, before `ExactOwner` executes `activateDialogAction`. `OnDismissListener` deletes `presented[spec.node]` and destroys `sheetFieldHost`/`sheetCanvas`. If an unrelated tick or HTTP revision bumps `snapshot.header.revision` before `activate_dialog_action` runs (`dialogs.rs:776-783`), Rust rejects the stale target, leaves the dialog open in `open_stack`, and sets `pending_tail_sync = true`, causing `ExactDialogHost.sync()` to abruptly re-pop the alert with all prompt field input wiped (whereas `AlertActionAdapter` at `ExactDialogHost.kt:175-177` waits for Rust to close via `EXDG`).
2. **Duplicate alert subtree rendered inside prompt `FrameLayout` (`ExactDialogHost.kt:448, 468-519`, `ExactCanvasView.kt:324-332`, `ExactFieldHost.kt:139-210`):** For `hasPromptField`, `presentAlert` sets native title, message `TextView`, and native buttons, and then attaches an `ExactCanvasView` with `renderRootOverride = spec.node` (the entire `<dialog>` root). `ExactCanvasView.onDraw` paints the entire `<dialog>` subtree (including duplicate title, message, and clickable action buttons) inside the clamped `fieldFrame`, and `ExactFieldHost` offsets the `EditText` below the layout-space title/message nodes.
3. **Disabled destructive button color clobber (`ExactDialogHost.kt:635-656`):** `bindAlertButton` calls `btn.setTextColor(0xFFD32F2F)` with a solid opaque integer color for destructive buttons, overwriting Android's disabled `ColorStateList` so a disabled destructive button renders full-opacity red instead of dimmed (contrast `AlertActionAdapter` at line `155` applying `alpha = 0.38f`).

### Reachable trigger
1. Open a prompt `AlertDialog` (`<dialog role="alertdialog">` containing an `<input>` and action buttons), or open any `AlertDialog` while periodic timer/HTTP revisions are active and tap an action button.
2. Observe duplicate message text and duplicate clickable buttons painted inside the prompt field container, or observe the alert close, wipe prompt input, and re-open when a revision races with the button tap.

### Actual vs. expected
- **Actual:** Prompt alerts duplicate the alert title/message/buttons inside `ExactCanvasView` and misplace the prompt `EditText`; regular `AlertDialog` button taps auto-dismiss ahead of Rust target acceptance; disabled destructive buttons remain full-opacity red.
- **Expected:** Render only the prompt input field(s) in prompt alerts (matching Apple's `alert.addTextField` adoption in `apple/swift/Dialogs.swift:322-326`), bind alert button listeners via `dialog.getButton(which).setOnClickListener(...)` after `show()` so Rust controls dismissal, and apply disabled dimming/state lists on destructive buttons.
