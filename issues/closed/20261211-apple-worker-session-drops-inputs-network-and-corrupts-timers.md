# iOS `WorkerSession` silently drops all `Press`/`Text` inputs and network fetches, and corrupts timer wakes

**Status:** Closed
**Systems:** apple (`inputs/worker.rs`), engine/core-engine (`src/lib.rs`, `src/submit.rs`, `src/clock_arm.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Routed `exact_worker_press` and `exact_worker_text` through `CoreEngine::post_shown` with their captured `ShownIdentity`, drained `self.loaded.take_work()` and dispatched `start` with worker-typed carrier FFI symbols in `apple/inputs/worker_carrier.rs` and `apple/transport/build.rs`, implemented `open_kept` and `take_kept`, aligned host and worker monotonic clock epochs, separated queued deadline wakes from unrelated events, refreshed published metadata on every turn, and recorded worker verdict errors.
**Severity:** P0
**Related:** LLP 1184 (silently dropped verdicts; stubbed work pumps; clock epochs), LLP 1250.001 D2, D3, LLP 1172.005 E1, E11, E12, LLP 1240.002 D4

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`apple/inputs/worker.rs` breaks input delivery, network transport, persistence, and timer scheduling on the off-main `WorkerSession`:

1. **All `Press` and `Text` inputs silently dropped (`worker.rs:84-99, 1022-1095`, `engine/core-engine/src/lib.rs:790-800`):** Boot calls `refresh_meta()` -> `shown_identity()` (`worker.rs:85`), setting `receiver.captured = true`. `exact_worker_press` and `exact_worker_text` ignore `_identity` and enqueue raw `Event::Shown`, which `CoreEngine::post` (`lib.rs:797-799`) rejects with `Verdict::WrongSession`. `drain_mailbox` ignores `Notification::Verdict`, so `press` returns `ok=true, queued=true` while silently producing zero revisions and empty `err` (confirmed by running a probe against `exact_worker_create_inputs` / `exact_worker_press`).
2. **All network fetches and `keep` persistence dropped (`worker.rs:239-253, 1141-1157, 1178-1196`):** `WorkerCore::take_work()` (`worker.rs:248-253`) returns `Vec::new()` without draining `self.loaded.take_work()`; `exact_worker_carrier_poll` (`worker.rs:1156`) clears `work_queue` without invoking `_start` (confirmed by probe: `carrier_poll` starts 0 requests for an HTTP source plan); `open_kept` and `take_kept` are stubs.
3. **Timer wake defects (`worker.rs:170-190, 344-351, 388, 1209-1272`, `engine/core-engine/src/submit.rs:194-199`, `clock_arm.rs:172-181`):** `pending_wake` can be consumed by an unrelated queued event ahead of the dummy `Event::Clock { by_ms: Some(0.0) }`, which then hits `CoreEngine::post` raw and is refused (`Verdict::AppRefused`); the worker boots on a 0-based `Instant::now()` epoch until `exact_worker_live_clock` switches to uptime ms (`hostNow()`), creating an epoch jump; and `refresh_meta()` only runs when `take_revision()` returns `Some(rev)`, so timers armed on no-revision turns never update `m.armed_deadline`.

### Reachable trigger
1. Create a `WorkerSession` via `exact_worker_create_inputs` on any plan with a press handler, text field, `source ... url "https://api.example/items"`, or timer.
2. Call `exact_worker_press`, `exact_worker_text`, `exact_worker_carrier_poll`, or `exact_worker_wake`.

### Actual vs. expected
- **Actual:** Every tap and text edit is silently dropped with `Verdict::WrongSession`, every network source starts 0 requests, `keep` state is dropped, and timer wakes suffer epoch mismatch, premature `pending_wake` consumption, and stale `armed_deadline`.
- **Expected:** Stamp `Event::Shown` with the captured shown identity, drain `self.loaded.take_work()` and dispatch `_start` in `exact_worker_carrier_poll`, implement `open_kept`/`take_kept`, and align clock epochs, `pending_wake`, and `armed_deadline` refreshes on every turn.
