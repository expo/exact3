# `tx_lazy` and `tx_wake` replay held clicks onto `disabled`/`[inert]` controls and mis-restore `input[type=radio]`

**Status:** Open
**Systems:** web (`web/src/tx_lazy.rs`, `web/src/tx_wake.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (boundaries, stale replay state)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

During pre-wake interaction replay in `web/src/tx_lazy.rs:488-495` and `web/src/tx_wake.rs:225-232`:

1. Queued clicks invoke `t._door(e)` without checking whether an earlier replayed action disabled `t` or marked an ancestor `[inert]` (`t.disabled || t.closest('[inert]')`).
2. Pre-wake form control state restoration checks `n.type === 'checkbox'` and omits `'radio'`, restoring radio inputs via `.value` instead of `.checked`.

### Reachable trigger
1. Queue two clicks before `tx_lazy` wakes, where the first click disables the second button or sets `[inert]` on its container (for example opening a modal).
2. Select an `input[type=radio]` before `tx_wake` completes hydration.

### Actual vs. expected
- **Actual:** The second held click executes on a disabled or inert control; pre-wake radio selections lose their `.checked` state on wake.
- **Expected:** Skip replaying held clicks when `t.disabled || t.closest('[inert]')`, and restore `.checked` for both `'checkbox'` and `'radio'` inputs.
