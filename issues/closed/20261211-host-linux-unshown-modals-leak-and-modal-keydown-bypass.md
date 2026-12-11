# `host/linux` `Host::settle` leaks unshown `open_modals` and `Host::heard` dispatches `keydown` behind open modals

**Status:** Closed
**Systems:** host/linux (`src/host.rs`), engine/core-engine (`src/terminal_companion.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Gated `self.companion.open_modals` synchronization in `Host::settle` (`host/linux/src/host.rs`) on `self.unshown.is_none()` so unshown modal changes stay tied to their revision, and changed `Host::heard` to pass `self.live_focus()` to `engine.dispatch_terminal_key` so obscured main-page controls cannot dispatch `keydown` behind open modals. Added regression coverage in `host/linux/tests/regressions.rs`.
**Severity:** P1
**Related:** LLP 1184 (two sources of truth; UI modality disagreement; out of order), LLP 1231 D2, D3, D11

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`host/linux/src/host.rs` breaks modal isolation and shown-revision atomicity in two places:

1. **Unshown `open_modals` leak (`host.rs:340-345, 362`):** While Revision 1 is queued in `self.unshown = Some(1)`, an action or timer calls `showModal("sure")` (Revision 2). `self.take()` returns early at line `362`, keeping `self.snapshot` at Revision 1 and `self.presented` at Revision 0, yet lines `341-345` unconditionally overwrite `self.companion.open_modals = self.engine.open_modals()` from Revision 2. The next `Escape`/`Back` dismisses the never-shown dialog, or `stage()` paints Revision 2's modal onto Revision 1's frame, violating `LLP 1231` shown semantics.
2. **Modal key leakage (`host.rs:546-557`):** When focus is on main-page control `A` and modal dialog `"sure"` opens, `self.focus` stays `Some(A)` while `live_focus()` returns `None` because `A` is absent from `presented.controls`. However, `Host::heard` passes raw `self.focus` (`Some(A)`) to `engine.dispatch_terminal_key(self.focus, dialog, name)`. Because `A` is not a descendant of `dialog`, `terminal_companion.rs:216-228` walks up from `A` to the page root without encountering `modal_slot`, firing main-page `keydown` handlers behind the open modal.

### Reachable trigger
1. Trigger `showModal` while a previous revision is still in `self.unshown`, then press `Escape` or paint a frame.
2. Focus a main-page control with an ancestor `keydown` handler, open a modal dialog, and press a key handled by that main-page ancestor.

### Actual vs. expected
- **Actual:** Revision 2's `open_modals` leaks into Revision 1/0 before presentation, and `keydown` events continue firing on obscured main-page handlers behind an open modal.
- **Expected:** Update `self.companion.open_modals` only when `self.unshown.is_none()` (synchronized with the taken snapshot), and pass `self.live_focus()` rather than raw `self.focus` in `Host::heard`.
