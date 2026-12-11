# `Handles::blocked` omits `Op::EditHostToken`, allowing a concurrent host carrier during `StartOpen`

**Status:** Closed
**Resolution:** Matched `Op::EditHostToken { host, .. }` in `Handles::blocked` (`session/src/handles.rs`) so concurrent host token edits return `Code::Busy` while `StartOpen` is running for that host, verified by `handles::tests::blocked_rejects_edit_host_token_while_start_open_is_running`.
**Systems:** Session server handle serialization (`session/src/handles.rs`, `session/src/lib.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (Mid-flight concurrency, Dropped plumbing)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`Handles::blocked` (`session/src/handles.rs:43-61`, invoked by `session/src/lib.rs:866-872, 981-993`) checks `Op::Host`, `Op::ReopenHost`, `Op::UndoHost`, `Op::StartOpen`, `Op::Wait`, `Op::Selection`, and `Op::EditStyle`, but omits `Op::EditHostToken`. While an asynchronous `StartOpen` owns a detached host on a background worker thread, `Op::EditHostToken` for the same host is not rejected with `Code::Busy`.

### Reachable trigger
1. Issue `Op::StartOpen { host: "ios", url: "/" }`, which detaches `"ios"` from `hosts.held` onto a background worker thread.
2. While that handle is `"running"`, issue `Op::EditHostToken { host: "ios", name: "accent", value: "#112233", range: None }`.

### Actual vs. expected
- **Actual:** `serve()` bypasses `Code::Busy` and calls `hosts.edit_token` -> `hosts.carrier("ios")`, spawning a second concurrent carrier in the same host directory. When the `StartOpen` worker finishes, `hosts.adopt` displaces the second carrier and discards its token edits and journal entries.
- **Expected:** Match `Op::EditHostToken { host, .. }` in `Handles::blocked` so concurrent token edits return `Code::Busy` while `StartOpen` is in flight.
