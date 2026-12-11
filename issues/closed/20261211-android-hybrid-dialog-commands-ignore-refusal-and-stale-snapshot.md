# `android/hybrid` `try_press_dialog` and `activate_dialog_action` mutate dialog state on refused events and stale snapshots

**Status:** Closed
**Resolution:** Updated `android/hybrid/src/dialogs.rs` and `android/hybrid/src/flight.rs` so `post_native_dialog_event` requires `Verdict::Accepted`, refused activations never close or mutate `open`, and declarative `commandfor`/`command` invokers defer until `take_delta`/`acknowledge_delta` advances `Session.snapshot` and applies same-turn imperative commands; also initialized `PresentedDialog` before installing `OnApplyWindowInsetsListener` in `ExactDialogHost.presentSheet`. Verified by `android/hybrid/tests/dialogs.rs::dialog_tests::refused_dialog_events_and_stale_snapshots_do_not_mutate_open_stack` and `imperative_close_in_show_modal_press_handler_keeps_dialog_closed`.
**Systems:** android/hybrid (`src/dialogs.rs`, `dialogs/ExactDialogHost.kt`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P0
**Related:** LLP 1184 (UI modality disagreement; out of order; mid-flight teardown)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`Session::try_press_dialog` (`android/hybrid/src/dialogs.rs:633-689`) and `Session::activate_dialog_action` (`dialogs.rs:758-794`) violate engine-owned dialog state transitions in two ways:

1. **Ignores `post_native_dialog_event` refusal (`dialogs.rs:642-687, 784-793`):** When `post_native_dialog_event` returns `false` (for example `Verdict::OutOfOrder`, `StaleGeneration`, or `Dropped` while a delta is in flight), both `try_press_dialog` (for declarative `command="show-modal"`, `"close"`, and `"request-close"`) and `activate_dialog_action` (line `792`) still unconditionally open or close the dialog and notify the engine.
2. **Evaluates `open_dialog` against stale `self.snapshot` (`dialogs.rs:654-668`):** When a declarative `commandfor="sheet-a" command="show-modal" press=onOpen` press handler runs during `drain_engine()` and mutates state to unmount `"sheet-a"`, mark it `inert=true`, or imperatively close it, `self.snapshot` has not yet advanced via `take_delta`. Line `665` calls `self.dialogs.open_dialog(&self.snapshot, target)` against the stale snapshot where `"sheet-a"` is still mounted, pushing the unmounted/closed dialog onto `self.dialogs.open` and syncing it back to the engine.
3. **Late-initialized `record` in sheet insets listener (`ExactDialogHost.kt:692-741`):** `presentSheet` installs `setOnApplyWindowInsetsListener` referencing `lateinit var record: PresentedDialog` (line `705-707`) before initializing `record` at line `741` and before `dialog.setContentView` at line `720`; any synchronous insets dispatch during content attachment throws `UninitializedPropertyAccessException`.

### Reachable trigger
1. Press a button with `commandfor="sheet-a" command="show-modal" press=onOpen` where `onOpen` unmounts `"sheet-a"`, marks it `inert`, or closes it, or press a dialog button / alert action while an incremental delta supersedes the target generation in `CoreEngine`.
2. Inspect `self.dialogs.open` and the subsequent `EXDG` tail delivered to `ExactDialogHost`.

### Actual vs. expected
- **Actual:** Refused or dropped dialog events still open or close dialogs in `Session`, and `open_dialog` opens dialogs that the press handler just unmounted or invalidated.
- **Expected:** Only execute declarative dialog transitions and `close_dialog_and_notify` when `post_native_dialog_event` succeeds (matching `apple/swift/Dialogs.swift:283-309`), reconcile against the post-turn engine state rather than a pre-delta snapshot, and initialize `PresentedDialog` before attaching listeners in `presentSheet`.
