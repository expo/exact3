# iOS `WorkerSession` has `set_wake` UAF window, non-joining `Worker::drop`, and 24 ms main-thread `take_waiting_ms` busy-spin

**Status:** Closed
**Resolution:** Wrapped `HostWake` in `Arc<HostWake>` so `set_wake` and wake callbacks hold a strong reference across invocation without racing `drop_fn`, added `Worker::stop_and_join` in `engine/worker/src/lib.rs` called by `WorkerSession::drop` before releasing `HostWake`, and updated `seen_seq` in `take_waiting_ms` so it waits on the condvar instead of busy-spinning.
**Systems:** apple (`inputs/worker.rs`), engine/worker (`src/lib.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (thread affinity, locks, and mid-flight teardown; unbounded spin), LLP 1250.001 D2, D3, RULES.md P2, P12

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`apple/inputs/worker.rs` and `engine/worker/src/lib.rs` have three concurrency and teardown bugs:

1. **`set_wake` UAF window (`worker.rs:428-455`):** `set_wake` extracts `(f, ctx)`, drops the mutex `m`, and invokes `f(ctx)` after unlocking, racing with `WorkerSession::drop` calling `drop_fn(ctx)` to release `WorkerWakeTarget`.
2. **Non-joining `Worker::drop` (`engine/worker/src/lib.rs:436-440`, `worker.rs:524-533`):** `Worker::drop` sets `stopping = true` without joining the `exact.engine` OS thread, allowing `exact_worker_free` to return while the worker thread can still invoke Swift FFI callbacks against torn-down state.
3. **24 ms main-thread busy-spin (`worker.rs:396-406, 459-488`):** `take_waiting_ms` never updates `start_seq` after seeing `m.publish_seq != start_seq` with `drain_mailbox() == None` (for example an `Acknowledge` notification), spinning in a tight `yield_now()` loop on the main thread for up to 24 ms during scroll jumps.

### Reachable trigger
1. Tear down a `WorkerSession` concurrently with a wake notification or active worker turn, or trigger a scroll jump while an `Acknowledge` notification increments `publish_seq` without a new revision.

### Actual vs. expected
- **Actual:** `set_wake` can invoke `f(ctx)` after `drop_fn(ctx)` frees `ctx`; the detached worker thread outlives `exact_worker_free`; `take_waiting_ms` busy-spins the main thread for up to 24 ms.
- **Expected:** Synchronize wake callback invocation with `drop_fn(ctx)` lifetime, join the `exact.engine` thread before `Worker::drop` / `exact_worker_free` returns, and update `start_seq` (or wait on a condvar) in `take_waiting_ms`.
