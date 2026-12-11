# `host/terminal` `Host::settle` prematurely acknowledges unflushed revisions and `handle_key` bypasses `is_armed`

**Status:** Closed
**Systems:** host/terminal (`src/host.rs`, `src/input.rs`, `src/vt.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Kept `self.pending_ack` held across repeated `Host::settle` calls until `Host::commit_presented` acknowledges the flushed revision (buffering commands in `pending_commands` and settling coalesced turns post-ack), and gated `Escape` modal dismissal, field typing/paste, and `Enter`/`Space` activation on `self.is_armed(...)`. Added regression tests in `host/terminal/tests/regressions.rs`.
**Severity:** P1
**Related:** LLP 1184 (back doors; out of order; UI modality disagreement), LLP 1211 D3

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Revision-atomic post-flush presentation (`LLP 1211 D3`) is broken in two places in `host/terminal/src/host.rs`:

1. **Premature acknowledgement (`host.rs:432-445`):** When `self.pending_ack == Some(prev_rev)` and a second `settle()` runs before `commit_presented()` (for example two events in one `read()`, or a wake plus timer tick), `take_revision_with_terminal` returns `Ok(None)` because `prev_rev` is in flight, and line `438` unconditionally acknowledges `prev_rev` and clears `self.pending_ack = None` before any frame bytes are flushed. If `take_revision_with_terminal` returns `Some`, that revision is also dropped without `snapshot.apply`.
2. **Bypassed post-flush arming (`host.rs:1044-1159, 1251-1288`):** Only `aria-keyshortcuts` (`host.rs:1096`) checks `self.is_armed(target)`. When a turn mounts a new dialog or confirmation button, `settle()` -> `reconcile_focus()` moves `self.focus` onto the unshown control before flush; typed-ahead `Enter`/`Space` (`host.rs:1251-1288`), field typing, or `Escape` (`host.rs:1109`) then activates or dismisses the unshown control/modal without checking `is_armed`.

### Reachable trigger
1. Deliver two keystrokes in a single `read()` where the first mounts a confirmation dialog or destructive button and the second is `Enter`, `Space`, or `Escape`.
2. Trace `Host::settle` and `handle_key` before `commit_presented()` flushes the frame to the terminal.

### Actual vs. expected
- **Actual:** `prev_rev` is acknowledged before the frame is flushed, and the second keystroke activates an unshown button or dismisses an unshown modal (contrast `host/linux/src/host.rs:361-364, 640-645`).
- **Expected:** Hold `self.pending_ack` until `commit_presented()` completes after flush, apply any taken revision instead of discarding it, and gate `Enter`/`Space`/`Escape`/field typing on `is_armed` for the presented revision.
