# `CoreEngine::dispatch_native_dialog` (`RequestClose`) is poisoned by stale commands from prior turns

**Status:** Closed
**Resolution:** Isolated `NativeEvent::RequestClose` command inspection in `engine/core-engine/src/input.rs` by saving and restoring unrelated prior commands via `Session::restore_commands` and checking both undrained turn commands and newly collected dialog commands before setting `allowed`.
**Systems:** Core engine native dialog input dispatch (`engine/core-engine/src/input.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P3
**Related:** LLP 1184 (Incomplete reset, Stale queue state)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`CoreEngine::dispatch_native_dialog` (`engine/core-engine/src/input.rs:731-753`) checks `if !session.drain_commands().is_empty()` at line 733 before dispatching `Cancel`, failing if any undrained command remained in `state.commands` from a prior unrelated turn. Conversely, `deliver_action` (`engine/core-engine/src/input.rs:830-845`, line 844) drains `"showModal"` before line 751 inspects `commands.is_empty()`.

### Reachable trigger
1. Run an action that enqueues an undrained command (e.g. `focus("field")`), which stays in `state.commands`.
2. Dispatch `NativeEvent::RequestClose` to an open native dialog (or have a dialog `Cancel` handler invoke `showModal(...)`).

### Actual vs. expected
- **Actual:** Stale commands from an earlier turn cause `RequestClose` to fail with `Verdict::CommitRefused` (`native.unhandled-commands`) instead of dispatching `Cancel`. Conversely, when a `Cancel` handler calls `showModal(...)`, `deliver_action` drains it before line 751 checks `commands.is_empty()`, reporting `allowed = true`.
- **Expected:** Isolate command inspection to commands produced by the `RequestClose` / `Cancel` turn itself and ensure dialog commands emitted by `Cancel` are observed before deciding `allowed`.
